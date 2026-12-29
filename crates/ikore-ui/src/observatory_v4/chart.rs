//! The notes of a project in its Sky (`N192`, `R13`–`R17`): where each one is, how bright, which
//! ones it is tied to, the figure its Stars draw, and what the agents read.
//!
//! Worked out once for each reading, away from the thread that draws.

use std::collections::HashMap;
use std::sync::Arc;

use ikore_core::persistence_service::{LogRunStatus, SkyReader};
use ikore_core::sky_survey::{NoteChange, SkySurvey, SurveySource, SurveyStar};
use ikore_core::sky_ui::SkyStarState;

use super::land::{Dice, Land, Pictures, hash};
use crate::pipelines_v4::world::Point2;
use crate::pulsations_v4::history::Ms;

/// The seven types of a note, in the order the panel lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Kind {
    Feature,
    Component,
    Contract,
    TestSuite,
    Decision,
    Hub,
    Glossary,
}

impl Kind {
    pub(crate) const ALL: [Self; 7] = [
        Self::Feature,
        Self::Component,
        Self::Contract,
        Self::TestSuite,
        Self::Decision,
        Self::Hub,
        Self::Glossary,
    ];

    pub(crate) fn words(self) -> &'static str {
        match self {
            Self::Feature => "feature",
            Self::Component => "component",
            Self::Contract => "contract",
            Self::TestSuite => "test-suite",
            Self::Decision => "decision",
            Self::Hub => "hub",
            Self::Glossary => "glossary",
        }
    }

    pub(crate) fn of(words: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|kind| kind.words() == words)
            .unwrap_or(Self::Component)
    }

    /// Its Stars say something that no code can show.
    fn is_about_words(self) -> bool {
        matches!(self, Self::Decision | Self::Glossary)
    }
}

/// The other end of a Line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Tie {
    pub(crate) note: usize,
    pub(crate) kind: String,
    /// The Line is declared in this note, and not in the other.
    pub(crate) out: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct Note {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) kind: Kind,
    /// Under `observatory/`.
    pub(crate) path: String,
    pub(crate) leaf: usize,
    pub(crate) at: Point2,
    pub(crate) stars: Vec<SurveyStar>,
    pub(crate) ties: Vec<Tie>,
    pub(crate) stale: usize,
    pub(crate) quarantined: usize,
    pub(crate) pending: usize,
    pub(crate) change: NoteChange,
    /// How much it matters, from 0 to 1: its Lines, its Stars and what agents read of it.
    pub(crate) light: f32,
    /// Its place among all by light: 0 is the brightest, 1 the faintest.
    pub(crate) rank: f32,
}

impl Note {
    pub(crate) fn needs(&self) -> usize {
        self.stale + self.quarantined
    }

    pub(crate) fn lines_out(&self) -> usize {
        self.ties.iter().filter(|tie| tie.out).count()
    }
}

pub(crate) fn broken(state: SkyStarState) -> bool {
    matches!(state, SkyStarState::Stale | SkyStarState::Quarantined)
}

/// An execution that read the Sky, with its agents together.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Reader {
    /// The execution, or the session when nothing is behind it.
    pub(crate) id: String,
    /// `Implementation #43`.
    pub(crate) title: String,
    pub(crate) agents: Vec<String>,
    /// The agent of the last read, and what it runs on.
    pub(crate) agent: String,
    pub(crate) pipeline: Option<String>,
    pub(crate) agent_id: String,
    pub(crate) status: LogRunStatus,
    pub(crate) branch: Option<String>,
    /// In the order they were read, each note once.
    pub(crate) marks: Vec<Mark>,
    pub(crate) last_step: Ms,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Mark {
    pub(crate) note: String,
    pub(crate) stars: Vec<String>,
    pub(crate) agent: String,
    pub(crate) at: Ms,
}

/// How long after an agent asked for a note it is still taken as reading it, when nothing else
/// came from it.
const READING_FOR: Ms = 90_000;

impl Reader {
    pub(crate) fn running(&self) -> bool {
        self.status == LogRunStatus::Running
    }

    /// The note its agent has in front now: the last it was given, while it did nothing else.
    pub(crate) fn reading_now(&self, now: Ms) -> Option<&Mark> {
        let last = self.marks.last()?;
        (self.running() && now - last.at < READING_FOR && self.last_step <= last.at + 1_500)
            .then_some(last)
    }
}

/// The sessions as the executions the developer knows, the newest first.
pub(crate) fn readers(sessions: Vec<SkyReader>) -> Vec<Reader> {
    let mut readers: Vec<Reader> = Vec::new();
    // The oldest first, so the reads of an execution stay in order.
    for session in sessions.into_iter().rev() {
        let run = session.run;
        let id = run.execution_id.clone().unwrap_or_else(|| run.id.clone());
        let marks = session.marks.into_iter().map(|mark| Mark {
            note: mark.constellation_id,
            stars: mark.stars,
            agent: run.agent.clone(),
            at: mark.at_ms,
        });
        let place = readers.iter().position(|reader| reader.id == id);
        let reader = match place {
            Some(place) => &mut readers[place],
            None => {
                readers.push(Reader {
                    title: match run.number {
                        Some(number) => format!("{} #{number}", run.pipeline),
                        None => run.pipeline.clone(),
                    },
                    id,
                    agents: Vec::new(),
                    agent: String::new(),
                    pipeline: run.pipeline_id.clone(),
                    agent_id: String::new(),
                    status: run.status,
                    branch: run.branch.clone(),
                    marks: Vec::new(),
                    last_step: 0,
                });
                let last = readers.len() - 1;
                &mut readers[last]
            }
        };
        // What still goes on speaks for the whole execution.
        if !reader.running() {
            reader.status = run.status;
        }
        reader.agent.clone_from(&run.agent);
        reader.agent_id.clone_from(&run.agent_id);
        reader.last_step = reader.last_step.max(session.last_step_ms);
        if !reader.agents.contains(&run.agent) {
            reader.agents.push(run.agent.clone());
        }
        for mark in marks {
            match reader
                .marks
                .iter_mut()
                .find(|known| known.note == mark.note)
            {
                Some(known) => {
                    for star in mark.stars {
                        if !known.stars.contains(&star) {
                            known.stars.push(star);
                        }
                    }
                }
                None => reader.marks.push(mark),
            }
        }
    }
    readers.sort_by_key(|reader| {
        std::cmp::Reverse(reader.marks.last().map_or(reader.last_step, |mark| mark.at))
    });
    readers
}

/// One project seen as a galaxy.
pub(crate) struct Galaxy {
    pub(crate) project: String,
    pub(crate) name: String,
    pub(crate) branch: Option<String>,
    pub(crate) source: SurveySource,
    pub(crate) coverage: Option<f32>,
    pub(crate) land: Arc<Land>,
    pub(crate) pictures: Pictures,
    pub(crate) notes: Vec<Note>,
    pub(crate) stars: usize,
    pub(crate) by_kind: [usize; 7],
    /// The notes with something to repair, the most of it first.
    pub(crate) broken: Vec<usize>,
    pub(crate) gone: usize,
    /// Where the name of each region covers the least of its brightest notes.
    pub(crate) names: Vec<Point2>,
    places: HashMap<String, usize>,
}

impl Galaxy {
    /// `reads` says how many times each note was read, by its id.
    pub(crate) fn chart(
        name: &str,
        survey: SkySurvey,
        reads: &HashMap<String, f32>,
        land: Arc<Land>,
        pictures: Pictures,
    ) -> Self {
        let places: HashMap<String, usize> = survey
            .notes
            .iter()
            .enumerate()
            .map(|(index, note)| (note.id.clone(), index))
            .collect();
        let mut notes: Vec<Note> = survey
            .notes
            .into_iter()
            .map(|note| {
                let kind = Kind::of(&note.kind);
                let leaf = home_of(&note.region, &note.stars, &land);
                let count = |state| note.stars.iter().filter(|star| star.state == state).count();
                let at = if kind.is_about_words() {
                    land.place_by_the_border(leaf, &note.id)
                } else {
                    land.place_in(leaf, &note.id)
                };
                Note {
                    kind,
                    leaf,
                    at,
                    stale: count(SkyStarState::Stale),
                    quarantined: count(SkyStarState::Quarantined),
                    pending: count(SkyStarState::Pending),
                    ties: Vec::new(),
                    change: note.change,
                    light: 0.0,
                    rank: 0.0,
                    id: note.id,
                    title: note.title,
                    path: note.path,
                    stars: note.stars,
                }
            })
            .collect();
        for line in survey.lines {
            let (from, to) = (line.from as usize, line.to as usize);
            if from >= notes.len() || to >= notes.len() {
                continue;
            }
            notes[from].ties.push(Tie {
                note: to,
                kind: line.kind.clone(),
                out: true,
            });
            notes[to].ties.push(Tie {
                note: from,
                kind: line.kind,
                out: false,
            });
        }
        shine(&mut notes, reads);
        let mut broken: Vec<usize> = (0..notes.len())
            .filter(|note| notes[*note].needs() > 0)
            .collect();
        broken.sort_by(|a, b| {
            let (a, b) = (&notes[*a], &notes[*b]);
            b.needs()
                .cmp(&a.needs())
                .then(b.light.total_cmp(&a.light))
                .then(a.title.cmp(&b.title))
        });
        Self {
            names: names(&land, &notes),
            project: survey.project_id,
            name: name.to_owned(),
            branch: survey.branch,
            source: survey.source,
            coverage: survey.coverage.map(|part| part as f32),
            stars: notes.iter().map(|note| note.stars.len()).sum(),
            by_kind: Kind::ALL.map(|kind| notes.iter().filter(|note| note.kind == kind).count()),
            broken,
            gone: survey.gone as usize,
            land,
            pictures,
            notes,
            places,
        }
    }

    pub(crate) fn find(&self, id: &str) -> Option<usize> {
        self.places.get(id).copied()
    }

    /// `N%` of the code with Stars, when it was measured.
    pub(crate) fn charted(&self) -> Option<String> {
        self.coverage.map(percent)
    }

    pub(crate) fn top_of(&self, note: usize) -> usize {
        self.land.leaves[self.notes[note].leaf].top
    }

    pub(crate) fn notes_in(&self, region: RegionId) -> usize {
        self.notes
            .iter()
            .filter(|note| match region {
                RegionId::Top(top) => self.land.leaves[note.leaf].top == top,
                RegionId::Leaf(leaf) => note.leaf == leaf,
            })
            .count()
    }

    /// The folder with more notes to repair, and how many, when it is worth saying.
    pub(crate) fn worst_folder(&self) -> Option<(&str, usize)> {
        let mut counts: HashMap<usize, usize> = HashMap::new();
        for note in &self.broken {
            *counts.entry(self.notes[*note].leaf).or_default() += 1;
        }
        let (leaf, count) = counts
            .into_iter()
            .max_by_key(|(leaf, count)| (*count, std::cmp::Reverse(*leaf)))?;
        (count >= 3 && count * 4 >= self.broken.len())
            .then(|| (self.land.leaves[leaf].name.as_str(), count))
    }
}

/// The room a name takes in the Sky when all of it is on screen.
const NAME: Point2 = [560.0, 150.0];

/// A place for the name of each region: near its middle, over as few of the notes that show from
/// far away as it can.
fn names(land: &Land, notes: &[Note]) -> Vec<Point2> {
    let limit = 340.0 / notes.len().max(1) as f32;
    let bright: Vec<Point2> = notes
        .iter()
        .filter(|note| note.rank < limit || note.needs() > 0)
        .map(|note| note.at)
        .collect();
    let half = NAME.map(|side| side * 0.5);
    land.tops
        .iter()
        .enumerate()
        .map(|(top, region)| {
            let [left, up, right, down] = region.bounds;
            let mut best = (f32::MAX, region.label);
            for step in 0..121 {
                let (column, row) = (step % 11, step / 11);
                let at = [
                    left + (right - left) * (column as f32 + 0.5) / 11.0,
                    up + (down - up) * (row as f32 + 0.5) / 11.0,
                ];
                let out = [[-0.7, 0.0], [0.7, 0.0], [0.0, 0.0], [0.0, 0.8], [0.0, -0.8]]
                    .iter()
                    .filter(|[x, y]| {
                        land.top_at([at[0] + half[0] * x, at[1] + half[1] * y]) != Some(top)
                    })
                    .count();
                let under = bright
                    .iter()
                    .filter(|[x, y]| (x - at[0]).abs() < half[0] && (y - at[1]).abs() < half[1])
                    .count();
                let far = (at[0] - region.label[0]).hypot(at[1] - region.label[1]);
                let cost = under as f32 + out as f32 * 6.0 + far / 160.0;
                if cost < best.0 {
                    best = (cost, at);
                }
            }
            best.1
        })
        .collect()
}

/// `46%`, rounded down as the app says it everywhere: 100% is only the whole.
pub(crate) fn percent(part: f32) -> String {
    format!("{}%", (part * 100.0 + 0.001).floor().clamp(0.0, 100.0))
}

/// A region from far away, or one inside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RegionId {
    Top(usize),
    Leaf(usize),
}

/// The region of the code a note is about: the one it says, or the one most of its Stars are in.
fn home_of(region: &Option<String>, stars: &[SurveyStar], land: &Land) -> usize {
    let said = region
        .as_deref()
        .map(|region| region.trim_end_matches('/'))
        .filter(|region| !region.is_empty() && *region != ".")
        .and_then(|region| land.leaf_of(region));
    if let Some(leaf) = said {
        return leaf;
    }
    let mut counts: HashMap<usize, usize> = HashMap::new();
    for leaf in stars
        .iter()
        .filter_map(|star| land.leaf_of(star.path.as_deref()?))
    {
        *counts.entry(leaf).or_default() += 1;
    }
    counts
        .into_iter()
        .max_by_key(|(leaf, count)| (*count, std::cmp::Reverse(*leaf)))
        .map(|(leaf, _)| leaf)
        // A decision about the whole project lives in its largest region.
        .or_else(|| {
            (0..land.leaves.len()).max_by(|a, b| {
                let (a, b) = (&land.leaves[*a], &land.leaves[*b]);
                a.symbols.total_cmp(&b.symbols)
            })
        })
        .unwrap_or_default()
}

/// The light of each note, and its place among all.
fn shine(notes: &mut [Note], reads: &HashMap<String, f32>) {
    let most_ties = notes.iter().map(|note| note.ties.len()).max().unwrap_or(0);
    let most_reads = reads.values().copied().fold(0.0, f32::max);
    // Nobody read anything yet: what is measured takes the whole scale.
    let whole = if most_reads > 0.0 { 1.0 } else { 0.6 };
    for note in notes.iter_mut() {
        let ties = note.ties.len() as f32 / most_ties.max(1) as f32;
        let stars = (note.stars.len() as f32 / 12.0).min(1.0);
        let read = reads.get(&note.id).copied().unwrap_or(0.0);
        let read = if most_reads > 0.0 {
            (1.0 + read).ln() / (1.0 + most_reads).ln()
        } else {
            0.0
        };
        note.light = if note.kind == Kind::Hub {
            1.0
        } else {
            ((0.18 * stars + 0.42 * ties.sqrt() + 0.4 * read) / whole).clamp(0.0, 0.97)
        };
    }
    let mut order: Vec<usize> = (0..notes.len()).collect();
    order.sort_by(|a, b| {
        notes[*b]
            .light
            .total_cmp(&notes[*a].light)
            // Two alike: the same one always comes first.
            .then_with(|| hash(&notes[*a].id).cmp(&hash(&notes[*b].id)))
    });
    let count = notes.len() as f32;
    for (place, note) in order.into_iter().enumerate() {
        let rank = place as f32 / count;
        let note = &mut notes[note];
        note.rank = rank;
        // Like the magnitudes of the stars: half of the size is the place among the others, so a
        // Sky where everything is alike still has bright and faint notes.
        if note.kind != Kind::Hub {
            note.light = (0.5 * note.light + 0.5 * (1.0 - rank)).min(0.97);
        }
    }
}

// ------------------------------------------------------------------ the figure of a note

/// A Star of the figure of a note.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Dot {
    /// From the middle of the note.
    pub(crate) from: Point2,
    /// The one it hangs from, or the note.
    pub(crate) parent: Option<usize>,
    /// Its turn to light up.
    pub(crate) turn: usize,
    pub(crate) size: f32,
}

/// The Stars of a note around it: an arm for each kind, always the same for the same note
/// (`R15`).
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Figure {
    /// In the order of the Stars of the note.
    pub(crate) dots: Vec<Dot>,
    /// From the middle of the note to the end of the farthest arm.
    pub(crate) reach: f32,
}

/// The kinds in the order their arms go around.
const ARMS: [&str; 10] = [
    "behavior",
    "contract",
    "invariant",
    "flow",
    "data-model",
    "config",
    "test",
    "decision",
    "glossary",
    "gotcha",
];
const STEP: f32 = 7.5;
/// Stars in a row before an arm branches.
const ARM: usize = 5;

impl Figure {
    pub(crate) fn of(note: &Note) -> Self {
        let mut arms: Vec<(&str, Vec<usize>)> = Vec::new();
        for (index, star) in note.stars.iter().enumerate() {
            match arms.iter_mut().find(|(kind, _)| *kind == star.kind) {
                Some((_, stars)) => stars.push(index),
                None => arms.push((&star.kind, vec![index])),
            }
        }
        let place = |kind: &str| {
            ARMS.iter()
                .position(|known| *known == kind)
                .unwrap_or(ARMS.len())
        };
        arms.sort_by_key(|(kind, _)| place(kind));
        let count = arms.len().max(1) as f32;
        let turn = Dice::of(&note.id).roll() * std::f32::consts::TAU;
        let mut dots = vec![
            Dot {
                from: [0.0, 0.0],
                parent: None,
                turn: 0,
                size: 0.0,
            };
            note.stars.len()
        ];
        let mut order = 0;
        for (arm, (kind, stars)) in arms.iter().enumerate() {
            // Only the kind and its own count shape an arm: a new Star does not redraw the rest.
            let mut dice = Dice::of(&format!("{}{kind}", note.id));
            let base = turn + arm as f32 * std::f32::consts::TAU / count + dice.lean() * 0.5;
            let mut angles: Vec<f32> = Vec::with_capacity(stars.len());
            for (step, star) in stars.iter().enumerate() {
                let (parent, angle) = if step == 0 {
                    (None, base)
                } else if step < ARM {
                    (Some(step - 1), angles[step - 1])
                } else {
                    // A long arm branches to one side and to the other.
                    let from = step - ARM + 1;
                    let side = if step % 2 == 0 { 0.8 } else { -0.8 };
                    (Some(from), angles[from] + side)
                };
                let angle = angle + dice.lean() * 0.75;
                let length = if step == 0 {
                    STEP * (1.3 + dice.roll() * 0.5)
                } else {
                    STEP * (0.85 + dice.roll() * 0.55)
                };
                let start = parent.map_or([0.0, 0.0], |parent| dots[stars[parent]].from);
                angles.push(angle);
                dots[*star] = Dot {
                    from: [
                        start[0] + angle.cos() * length,
                        start[1] + angle.sin() * length,
                    ],
                    parent: parent.map(|parent| stars[parent]),
                    turn: order,
                    size: dice.roll(),
                };
                order += 1;
            }
        }
        apart(&mut dots);
        let far = dots
            .iter()
            .map(|dot| dot.from[0].hypot(dot.from[1]))
            .fold(STEP, f32::max);
        Self {
            dots,
            reach: far + STEP * 0.9,
        }
    }
}

/// Pushes Stars that fell on each other apart, always the same way.
fn apart(dots: &mut [Dot]) {
    let least = STEP * 0.72;
    for _ in 0..24 {
        let mut moved = false;
        for a in 0..dots.len() {
            let from = dots[a].from;
            let middle = from[0].hypot(from[1]);
            if middle < STEP && middle > 0.01 {
                let push = STEP / middle;
                dots[a].from = [from[0] * push, from[1] * push];
                moved = true;
            }
            for b in a + 1..dots.len() {
                let (x, y) = (
                    dots[b].from[0] - dots[a].from[0],
                    dots[b].from[1] - dots[a].from[1],
                );
                let away = x.hypot(y);
                if away >= least {
                    continue;
                }
                let (x, y) = if away < 0.01 {
                    (1.0, 0.0)
                } else {
                    (x / away, y / away)
                };
                let push = (least - away) * 0.5 + 0.01;
                dots[a].from = [dots[a].from[0] - x * push, dots[a].from[1] - y * push];
                dots[b].from = [dots[b].from[0] + x * push, dots[b].from[1] + y * push];
                moved = true;
            }
        }
        if !moved {
            break;
        }
    }
}

#[cfg(test)]
#[path = "chart_tests.rs"]
mod tests;
