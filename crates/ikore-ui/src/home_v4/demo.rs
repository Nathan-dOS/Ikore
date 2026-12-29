//! The offline demonstration of the Home: the front page of `Prototipo-v4-Home.html`, so the app
//! and the approved prototype are compared with the same content (`4.6.7`), and the large one the
//! latency gate measures. `ikore` is the week of the `Pulsations` demonstration, so a pulse opens
//! there. It only feeds the screen: nothing runs and no model is called.
//!
//! What the prototype shows of the Self-improvement waits for the Feature 14 (`F28-C4-D06`).

use std::collections::HashMap;

use gpui::Context;
use ikore_core::persistence_service::{
    AgentHistory, AgentTurn, AgentWait, DayUsage, HomeProject, HomeReading, NeedsYouItem,
    PulseHistory, RunFiles, RunHistory, SessionStatus, TurnEnd, WaitFor,
};
use ikore_core::terminals::{CliAvailability, CliBackend, TerminalsSnapshot};

use super::{Place, Visit};
use crate::app_model::{AppModel, AppView};
use crate::needs_you::demo as needs;
use crate::needs_you::words::Act;
use crate::pipelines_v4::demo::PROJECT;
use crate::pulsations_v4::history::{DAY, HOUR, MINUTE, Ms};
use crate::pulsations_v4::timeline::{day_start, local};

const STORE: &str = "proj-store";
const DOCS: &str = "proj-docs";

/// An agent and when it worked, in minutes ago.
struct Turn {
    name: &'static str,
    model: &'static str,
    from: i64,
    to: Option<i64>,
    said: &'static str,
}

fn turn(
    name: &'static str,
    model: &'static str,
    from: i64,
    to: Option<i64>,
    said: &'static str,
) -> Turn {
    Turn {
        name,
        model,
        from,
        to,
        said,
    }
}

/// A run as the demonstration writes it.
struct Told {
    id: String,
    pipeline: (&'static str, &'static str),
    number: u64,
    branch: &'static str,
    title: &'static str,
    status: SessionStatus,
    end: Option<i64>,
    turns: Vec<Turn>,
    /// The last agent stood still: since when, until when and for what.
    wait: Option<(i64, Option<i64>, WaitFor)>,
}

const IMPLEMENTATION: (&str, &str) = ("implementation", "Implementation");

fn run(now: Ms, told: Told) -> RunHistory {
    let at = |minutes: i64| now - minutes * MINUTE;
    let mut agents: Vec<AgentHistory> = Vec::new();
    let last = told.turns.len().saturating_sub(1);
    for (index, turn) in told.turns.iter().enumerate() {
        let failed = told.status == SessionStatus::Failed && index == last;
        let worked = AgentTurn {
            start_ms: at(turn.from),
            end_ms: turn.to.map(at),
            end: match turn.to {
                None => TurnEnd::Running,
                Some(_) if failed => TurnEnd::Failed,
                Some(_) => TurnEnd::Done,
            },
        };
        if let Some(known) = agents.iter_mut().find(|agent| agent.name == turn.name) {
            known.turns.push(worked);
            continue;
        }
        agents.push(AgentHistory {
            agent_id: turn.name.to_lowercase(),
            name: turn.name.into(),
            model: Some(turn.model.into()),
            turns: vec![worked],
            summary: (!failed && !turn.said.is_empty()).then(|| turn.said.into()),
            error: failed.then(|| turn.said.into()),
            tokens: Some(38_000 + 9_000 * index as u64),
            ..Default::default()
        });
    }
    if let (Some((from, to, wait)), Some(agent)) = (told.wait, agents.last_mut()) {
        agent.waits.push(AgentWait {
            start_ms: at(from),
            end_ms: to.map(at),
            wait,
        });
    }
    let start = told.turns.first().map_or(0, |turn| turn.from);
    RunHistory {
        id: told.id,
        number: told.number,
        pipeline_id: told.pipeline.0.into(),
        pipeline_name: told.pipeline.1.into(),
        branch: Some(told.branch.into()),
        status: told.status,
        trigger_kind: "manual".into(),
        background: false,
        title: (!told.title.is_empty()).then(|| told.title.into()),
        error: None,
        start_ms: at(start),
        end_ms: told.end.map(at),
        agents,
        roster: Vec::new(),
        origin: None,
    }
}

fn store(now: Ms) -> Vec<RunHistory> {
    use SessionStatus::{Completed, Failed, NeedsYou, WaitingQuota};
    let sonnet = "sonnet 5.5";
    let told = |id: &str, pipeline, number, title, status, end, turns, wait| Told {
        id: id.into(),
        pipeline,
        number,
        branch: "develop",
        title,
        status,
        end,
        turns,
        wait,
    };
    let all = vec![
        told(
            "exec-store-5",
            ("nightly-tests", "Nightly tests"),
            5,
            "",
            Failed,
            Some(600),
            vec![turn(
                "Fagulha",
                "gemini",
                640,
                Some(600),
                "payments::refund_twice answered 500",
            )],
            None,
        ),
        told(
            "exec-store-9",
            IMPLEMENTATION,
            9,
            "Filter the orders by date",
            Completed,
            Some(400),
            vec![
                turn(
                    "Coral",
                    sonnet,
                    455,
                    Some(431),
                    "The filter reads the index",
                ),
                turn("Tordo", "codex", 444, Some(420), "9 tests pass"),
                turn("Breu", "opus 5.5", 431, Some(400), "Approved"),
            ],
            None,
        ),
        told(
            "exec-store-11",
            ("pr-review", "PR review"),
            30,
            "",
            Completed,
            Some(330),
            vec![
                turn("Trevo", sonnet, 430, Some(412), "Read 11 files"),
                turn("Trevo", sonnet, 362, Some(330), "2 comments, none blocks"),
                turn("Musgo", "haiku 5.5", 358, Some(330), "Wrote the summary"),
            ],
            Some((412, Some(362), WaitFor::Quota)),
        ),
        told(
            "exec-store-10",
            IMPLEMENTATION,
            10,
            "Refund a part of a payment",
            Completed,
            Some(262),
            vec![
                turn("Coral", sonnet, 300, Some(284), "The amount is checked"),
                turn("Tordo", "codex", 290, Some(272), "14 tests pass"),
                turn("Breu", "opus 5.5", 281, Some(262), "Approved"),
            ],
            None,
        ),
        told(
            "exec-store-12",
            IMPLEMENTATION,
            12,
            "Log in with a session of 12 hours",
            NeedsYou,
            None,
            vec![
                turn("Cobre", sonnet, 97, Some(64), "The password uses argon2"),
                turn("Tordo", "codex", 75, Some(50), "31 tests pass"),
                turn(
                    "Breu",
                    "opus 5.5",
                    50,
                    Some(26),
                    "The 12 hours are fixed in the code",
                ),
            ],
            Some((26, None, WaitFor::Review)),
        ),
        told(
            "exec-store-31",
            ("pr-review", "PR review"),
            31,
            "",
            WaitingQuota,
            None,
            vec![turn("Trevo", sonnet, 44, Some(19), "Read 4 of 9 files")],
            Some((19, None, WaitFor::Quota)),
        ),
    ];
    all.into_iter().map(|told| run(now, told)).collect()
}

fn docs(now: Ms) -> Vec<RunHistory> {
    use SessionStatus::{Completed, NeedsYou, Running};
    let told = |id: &str, pipeline, number, title, status, end, turns, wait| Told {
        id: id.into(),
        pipeline,
        number,
        branch: "main",
        title,
        status,
        end,
        turns,
        wait,
    };
    let all = vec![
        told(
            "exec-docs-8",
            ("sync-docs", "Sync docs"),
            8,
            "",
            Completed,
            Some(372),
            vec![turn(
                "Orvalho",
                "sonnet 5.5",
                396,
                Some(372),
                "The API pages follow the new names",
            )],
            None,
        ),
        told(
            "exec-docs-22",
            ("notes", "Notes"),
            22,
            "",
            Completed,
            Some(316),
            vec![turn(
                "Musgo",
                "haiku 5.5",
                330,
                Some(316),
                "The summary of yesterday's meeting",
            )],
            None,
        ),
        told(
            "exec-docs-18",
            ("create-feature", "Create feature"),
            18,
            "Search in the old notes",
            NeedsYou,
            None,
            vec![turn(
                "Junco",
                "opus 5.5",
                150,
                Some(120),
                "Step 1 of 6, Conversation",
            )],
            Some((120, None, WaitFor::Answer)),
        ),
        told(
            "exec-docs-9",
            ("sync-docs", "Sync docs"),
            9,
            "",
            NeedsYou,
            None,
            vec![
                turn("Orvalho", "sonnet 5.5", 78, Some(64), "First round"),
                turn("Prisma", "haiku 5.5", 64, Some(58), "3 checks fail"),
                turn("Orvalho", "sonnet 5.5", 58, Some(44), ""),
                turn("Prisma", "haiku 5.5", 44, Some(40), ""),
                turn("Orvalho", "sonnet 5.5", 40, Some(31), ""),
                turn("Prisma", "haiku 5.5", 31, Some(27), ""),
            ],
            Some((27, None, WaitFor::Review)),
        ),
        told(
            "exec-docs-23",
            ("star-repair", "star-repair"),
            8,
            "",
            Running,
            None,
            vec![turn(
                "Quartzo",
                "sonnet 5.5",
                11,
                None,
                "Checks 6 Stars against the code",
            )],
            None,
        ),
    ];
    all.into_iter().map(|told| run(now, told)).collect()
}

/// The projects the large demonstration adds: name, agent and what it asks.
const NAMES: [(&str, &str, &str); 9] = [
    (
        "atlas-web",
        "Pinho",
        "Should the map load every tile at once?",
    ),
    (
        "payments",
        "Garoa",
        "Run the migration now, or after the deploy?",
    ),
    ("island-game", "Brasa", "Keep the old save format?"),
    ("site-docs", "Sal", "Split the task in two?"),
    ("infra-k8s", "Garnet", "Change the date library?"),
    ("app-desktop", "Neve", "Accept the warning of the linter?"),
    (
        "cli-tools",
        "Areia",
        "Keep the old flag for one more version?",
    ),
    ("design-system", "Lirio", "Rename the tokens too?"),
    ("data-etl", "Bruma", "Drop the rows without a date?"),
];

/// Projects of the large demonstration, with the runs of a working day.
fn others(now: Ms) -> Vec<HomeProject> {
    let mut dice = Dice(11);
    NAMES
        .iter()
        .enumerate()
        .map(|(index, (name, agent, _))| {
            let id = format!("proj-large-{index}");
            let mut runs = Vec::new();
            let mut number = 3 + dice.up_to(40) as u64;
            let mut step = |from: i64, to: Option<i64>, status, wait, number: u64| {
                let middle = to.map_or(from / 3, |to| to + (from - to) / 2);
                let mut turns = vec![turn(agent, "sonnet 5.5", from, Some(middle), "Wrote it")];
                if from - middle > 6 {
                    let end = to.or_else(|| wait_start(&wait));
                    turns.push(turn("Lince", "codex", middle, end, "Tests it"));
                }
                runs.push(run(
                    now,
                    Told {
                        id: format!("{id}-{number}"),
                        pipeline: IMPLEMENTATION,
                        number,
                        branch: "main",
                        title: "A task of this project",
                        status,
                        end: to,
                        turns,
                        wait,
                    },
                ));
            };
            // Six days, denser today.
            for day in (1..=6).rev() {
                for _ in 0..3 + dice.up_to(5) {
                    let from = day * 1_440 + dice.up_to(480) - 240;
                    let status = if dice.up_to(10) == 0 {
                        SessionStatus::Failed
                    } else {
                        SessionStatus::Completed
                    };
                    step(from, Some(from - 12 - dice.up_to(50)), status, None, number);
                    number += 1;
                }
            }
            let mut from = 470 - dice.up_to(40);
            while from > 100 {
                let to = from - 14 - dice.up_to(55);
                step(from, Some(to), SessionStatus::Completed, None, number);
                from = to - 8 - dice.up_to(60);
                number += 1;
            }
            step(
                38 + dice.up_to(20),
                None,
                SessionStatus::Running,
                None,
                number,
            );
            number += 1;
            let since = 12 + dice.up_to(20);
            step(
                since + 30,
                None,
                SessionStatus::NeedsYou,
                Some((since, None, WaitFor::Answer)),
                number,
            );
            HomeProject {
                name: (*name).into(),
                branch: Some("main".into()),
                history: PulseHistory {
                    runs,
                    truncated: false,
                },
                id,
                files: HashMap::new(),
            }
        })
        .collect()
}

fn wait_start(wait: &Option<(i64, Option<i64>, WaitFor)>) -> Option<i64> {
    wait.map(|(from, _, _)| from)
}

/// The same throws every time.
struct Dice(u32);

impl Dice {
    fn up_to(&mut self, most: i64) -> i64 {
        self.0 = self.0.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        i64::from((self.0 >> 16) & 0x7fff) % most.max(1)
    }
}

pub(crate) fn reading(now: Ms, large: bool) -> HomeReading {
    let files = |list: &[(&str, &[&str])]| -> HashMap<String, RunFiles> {
        list.iter()
            .map(|(run, paths)| {
                let files = RunFiles {
                    paths: paths.iter().map(|path| (*path).to_owned()).collect(),
                    count: paths.len(),
                };
                ((*run).to_owned(), files)
            })
            .collect()
    };
    let project = |id: &str, name: &str, branch: &str, runs: Vec<RunHistory>, files| HomeProject {
        id: id.into(),
        name: name.into(),
        branch: Some(branch.into()),
        history: PulseHistory {
            runs,
            truncated: false,
        },
        files,
    };
    let own = crate::pulsations_v4::demo::history(now, false);
    let mut projects = vec![
        project(PROJECT, "ikore", "main", own.runs, HashMap::new()),
        project(STORE, "loja-api", "develop", store(now), HashMap::new()),
        project(
            DOCS,
            "docs-site",
            "main",
            docs(now),
            files(&[
                (
                    "exec-docs-8",
                    &[
                        "docs/api-v2.md",
                        "docs/errors.md",
                        "docs/login.md",
                        "docs/index.md",
                    ],
                ),
                ("exec-docs-22", &["notes/meeting.md"]),
            ]),
        ),
    ];
    if large {
        projects.extend(others(now));
    }
    let days = [
        (120, 40),
        (90, 30),
        (60, 20),
        (30, 10),
        (150, 70),
        (210, 90),
        (180, 100),
    ];
    let shares: [(&str, &str, i64); 5] = [
        (PROJECT, "sonnet 5.5", 46),
        (PROJECT, "opus 5.5", 27),
        (STORE, "codex", 14),
        (DOCS, "haiku 5.5", 9),
        (STORE, "gemini", 4),
    ];
    let usage = days
        .iter()
        .rev()
        .enumerate()
        .flat_map(|(back, (input, output))| {
            let day = local(now - back as Ms * DAY).date_naive().to_string();
            shares.map(|(project, model, part)| DayUsage {
                project_id: Some(project.into()),
                day: day.clone(),
                model: model.into(),
                input: input * 10 * part,
                output: output * 10 * part,
                total: (input + output) * 10 * part,
            })
        })
        .collect();
    HomeReading {
        projects,
        usage,
        unread: Vec::new(),
    }
}

/// What waits, in the order the core gives: what holds more runs, then the oldest.
pub(crate) fn queue(large: bool) -> Vec<NeedsYouItem> {
    let mut items = needs::home_items();
    if large {
        for (index, (name, agent, asks)) in NAMES.iter().enumerate() {
            let id = format!("proj-large-{index}");
            items.push(needs::small_question((&id, name), (agent, asks), index));
        }
    }
    items
}

impl AppModel {
    pub(crate) fn seed_home_demo(&mut self, large: bool, cx: &mut Context<Self>) {
        self.seed_pulsations_demo(false, cx);
        let now = self.home_v4.now();
        let reading = reading(now, large);
        let pulses = reading
            .projects
            .iter()
            .map(|project| super::joined(project.history.clone(), now))
            .collect();
        // Yesterday at two past seven in the evening, as the prototype has it.
        let left = day_start(day_start(now) - 1) + 19 * HOUR + 2 * MINUTE;
        self.home_v4.demo = true;
        self.home_v4.visit = Some(Visit {
            since: Some(left),
            away: now - left,
            seen_at: Some(now),
            seen: std::iter::once(("files:exec-docs-22".to_owned(), now)).collect(),
            resolved: Vec::new(),
        });
        self.home_v4.place = Some(Place {
            project: self.open_project_id(cx),
            view: AppView::Workspace,
            what: Some("crates/ikore-ui/src/pulsations_v4/lanes.rs".into()),
        });
        self.needs_you.seed(queue(large));
        let found = |backend: CliBackend, version: &str| CliAvailability {
            backend,
            version: Some(version.into()),
            ..crate::companion_demo::claude_found()
        };
        let discovery = vec![
            found(CliBackend::Claude, "2.1.354"),
            found(CliBackend::Codex, "0.98.2"),
            found(CliBackend::Gemini, "0.41.0"),
        ];
        self.agents.update(cx, |agents, _| {
            let snapshot = agents.snapshot.get_or_insert_with(|| TerminalsSnapshot {
                project_id: PROJECT.into(),
                agents: Vec::new(),
                free_form_slots: Vec::new(),
                archived_free_form_slots: Vec::new(),
                automation_slots: Vec::new(),
                discovery: Vec::new(),
            });
            snapshot.discovery = discovery;
        });
        self.take_home(reading, pulses);
        cx.notify();
    }
}

/// An answer of the demonstration moves its run, as the prototype does: it ends, or goes on with
/// the agent that asked. Nothing really runs.
pub(crate) fn answered(
    model: &mut AppModel,
    item: &NeedsYouItem,
    act: &Act,
    cx: &mut Context<AppModel>,
) {
    let Some(run) = &item.run else {
        return;
    };
    if !model.home_v4.demo || *act == Act::LetItWait {
        return;
    }
    let now = model.home_v4.now();
    let Some(project) = model
        .home_v4
        .projects
        .iter_mut()
        .find(|project| project.id == item.project_id)
    else {
        return;
    };
    let mut runs = history_of(project).runs;
    let Some(moved) = runs.iter_mut().find(|known| known.id == run.execution_id) else {
        return;
    };
    let mut asked = None;
    for agent in &mut moved.agents {
        for wait in agent.waits.iter_mut().filter(|wait| wait.end_ms.is_none()) {
            wait.end_ms = Some(now);
            asked = Some(agent.agent_id.clone());
        }
    }
    let ended = match act {
        Act::Approve => Some(SessionStatus::Completed),
        Act::Stop => Some(SessionStatus::Cancelled),
        _ => None,
    };
    if let Some(status) = ended {
        (moved.status, moved.end_ms) = (status, Some(now));
    } else {
        moved.status = SessionStatus::Running;
        let agent = moved
            .agents
            .iter_mut()
            .find(|agent| Some(&agent.agent_id) == asked.as_ref());
        if let Some(agent) = agent {
            agent.turns.push(AgentTurn {
                start_ms: now,
                end_ms: None,
                end: TurnEnd::Running,
            });
        }
    }
    let history = PulseHistory {
        runs,
        truncated: false,
    };
    project.pulses = std::rc::Rc::new(super::joined(history.clone(), now));
    if model.pulsations_v4.project_id.as_deref() == Some(&item.project_id) {
        model.take_pulse_history(history, cx);
    }
}

fn history_of(project: &super::Project) -> PulseHistory {
    let runs = project.pulses.runs.iter();
    PulseHistory {
        runs: runs.map(|run| run.data.clone()).collect(),
        truncated: false,
    }
}

/// The runs of the project a trip opened, in the demonstration of `Pulsations`.
pub(super) fn open_project(model: &mut AppModel, cx: &mut Context<AppModel>) {
    let open = model.open_project_id(cx);
    if model.pulsations_v4.project_id == open {
        return;
    }
    if open.as_deref() == Some(PROJECT) {
        model.seed_pulsations_demo(false, cx);
        return;
    }
    let history = open
        .as_deref()
        .and_then(|id| model.home_v4.project(id))
        .map(history_of)
        .unwrap_or_default();
    model.pulsations_v4.project_id = open;
    model.pulsations_v4.level = crate::pulsations_v4::Level::Lanes;
    model.take_pulse_history(history, cx);
}
