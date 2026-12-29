//! The offline demonstration of `Pulsations`: the week of `Prototipo-v4-Pulsacoes.html`, so the
//! app and the approved prototype are compared with the same content (`4.6.7`), and the large
//! one the latency gate measures. It only feeds the screen: nothing runs and no model is called.

use std::sync::Arc;

use ikore_contracts::identity::AgentId;
use ikore_contracts::pipeline_file::{
    ActionNodeKind, ActionNodeV1, LinkKind, PipelineFileV1, PortTrigger, ScheduleV1,
};
use ikore_core::persistence_service::{
    AgentHistory, AgentTurn, AgentWait, IMPLEMENTATION_PIPELINE, PulseHistory, RunHistory,
    RunLinkKind, RunOrigin, SessionStatus, TurnEnd, WaitFor,
};

use super::history::{HOUR, MINUTE, Ms, SECOND};
use super::timeline::{day_start, next_day};
use crate::pipelines_v4::actions::{mk_agent, mk_link};
use crate::pipelines_v4::{
    GridTileKind, InterPipelineArrow, PipelineTileEntry, PipelinesLocalLayout, TileUrgency,
    build_simple_pipeline_file,
};

const MAIN: &str = "main";
const ZOOM: &str = "feat/canvas-zoom";
const QUOTA: &str = "fix/quota-retry";

/// The run that waits for the developer and the one that writes code now.
pub(crate) const WAITING: &str = "pulse-implementation-42";
pub(crate) const LIVE: &str = "pulse-implementation-43";

/// An agent of the demonstration: id, name, model, what it hands on.
type Member = (&'static str, &'static str, &'static str, &'static str);

struct Cast {
    id: &'static str,
    name: &'static str,
    cell: (usize, usize),
    agents: &'static [Member],
    actions: &'static [(&'static str, &'static str, ActionNodeKind)],
    links: &'static [(&'static str, &'static str, &'static str)],
    last: u64,
    /// Only in the large demonstration.
    extra: bool,
}

const CAST: &[Cast] = &[
    Cast {
        id: "create-feature",
        name: "Create feature",
        cell: (0, 0),
        agents: &[
            ("feature-agent", "Ambar", "opus 5.5", "feature.md"),
            ("visualizer", "Coral", "haiku 5.5", "draft.html"),
        ],
        actions: &[("save-feature", "Create feature", ActionNodeKind::Commit)],
        links: &[
            ("feature-agent", "save-feature", "feature.md"),
            ("feature-agent", "visualizer", "draft.md"),
        ],
        last: 17,
        extra: false,
    },
    Cast {
        id: IMPLEMENTATION_PIPELINE,
        name: "Implementation",
        cell: (1, 0),
        agents: &[
            ("intake", "Rio", "haiku 5.5", "request.json"),
            ("specifier", "Nuvem", "opus 5.5", "plan.json"),
            ("code", "Ferro", "sonnet 5.5", "patch-notes.md"),
            ("tests", "Lince", "codex", "tests.json"),
            ("visual-tests", "Vidro", "sonnet 5.5", "captures.zip"),
            ("reviewer", "Bruma", "opus 5.5", "opinion.json"),
            ("visualizer", "Prisma", "haiku 5.5", "checkpoint.html"),
        ],
        actions: &[("commit", "Commit", ActionNodeKind::Commit)],
        links: &[
            ("intake", "specifier", "request.json"),
            ("specifier", "code", "plan.json"),
            ("code", "tests", "patch-notes.md"),
            ("code", "visual-tests", "patch-notes.md"),
            ("tests", "reviewer", "tests.json"),
            ("visual-tests", "reviewer", "captures.zip"),
            ("reviewer", "visualizer", "opinion.json"),
            ("reviewer", "commit", "approval"),
        ],
        last: 43,
        extra: false,
    },
    Cast {
        id: "security-review",
        name: "Security review",
        cell: (2, 0),
        agents: &[
            ("security-reviewer", "Agata", "opus 5.5", "findings.json"),
            ("second-reviewer", "Turmalina", "codex", "findings-2.json"),
            ("summary-writer", "Jaspe", "haiku 5.5", "opinion.md"),
        ],
        actions: &[],
        links: &[
            ("security-reviewer", "second-reviewer", "findings.json"),
            ("second-reviewer", "summary-writer", "findings-2.json"),
        ],
        last: 12,
        extra: false,
    },
    Cast {
        id: "commit",
        name: "Commit",
        cell: (1, 1),
        agents: &[
            ("message-writer", "Onix", "haiku 5.5", "message.txt"),
            ("hook-fixer", "Hera", "sonnet 5.5", "fix"),
        ],
        actions: &[("git-commit", "git commit", ActionNodeKind::Commit)],
        links: &[
            ("message-writer", "git-commit", "message.txt"),
            ("git-commit", "hook-fixer", "hook failure"),
        ],
        last: 58,
        extra: false,
    },
    Cast {
        id: "pr",
        name: "PR",
        cell: (2, 1),
        agents: &[("pr-writer", "Vereda", "sonnet 5.5", "summary.md")],
        actions: &[
            ("open-pr", "Open PR", ActionNodeKind::PullRequest),
            ("wait-checks", "Wait for checks", ActionNodeKind::WaitChecks),
        ],
        links: &[
            ("pr-writer", "open-pr", "summary.md"),
            ("open-pr", "wait-checks", "PR opened"),
        ],
        last: 14,
        extra: false,
    },
    Cast {
        id: "star-repair",
        name: "star-repair",
        cell: (1, 2),
        agents: &[
            ("repairer", "Quartzo", "sonnet 5.5", "stars.json"),
            ("star-checker", "Farol", "haiku 5.5", "stars-ok.json"),
        ],
        actions: &[],
        links: &[("repairer", "star-checker", "stars.json")],
        last: 7,
        extra: false,
    },
    Cast {
        id: "docs-sync",
        name: "Docs sync",
        cell: (2, 2),
        agents: &[
            ("docs-writer", "Salvia", "sonnet 5.5", "docs.diff"),
            ("docs-checker", "Eco", "haiku 5.5", "ok.json"),
        ],
        actions: &[],
        links: &[("docs-writer", "docs-checker", "docs.diff")],
        last: 5,
        extra: false,
    },
    Cast {
        id: "learning",
        name: "Learning",
        cell: (0, 1),
        agents: &[("learner", "Pendulo", "haiku 5.5", "lessons.json")],
        actions: &[("save-to-sky", "Save to the Sky", ActionNodeKind::Commit)],
        links: &[("learner", "save-to-sky", "lessons.json")],
        last: 21,
        extra: false,
    },
    extra(
        "lint",
        "Lint",
        &[("linter", "Zinco", "haiku 5.5", "lint.json")],
    ),
    extra(
        "pr-review",
        "PR review",
        &[
            ("pr-reader", "Musgo", "haiku 5.5", "notes.json"),
            ("pr-reviewer", "Trevo", "sonnet 5.5", "review.json"),
            ("pr-second", "Granito", "gemini", "review-2.json"),
        ],
    ),
    extra(
        "translation",
        "Translation",
        &[
            ("translator", "Mare", "sonnet 5.5", "text.md"),
            ("proofreader", "Nacar", "haiku 5.5", "ok.json"),
        ],
    ),
    extra(
        "night-tests",
        "Night tests",
        &[
            ("night-tester", "Fagulha", "gemini", "tests.json"),
            ("night-writer", "Areia", "haiku 5.5", "report.md"),
        ],
    ),
    extra(
        "benchmarks",
        "Benchmarks",
        &[
            ("measurer", "Duna", "codex", "numbers.json"),
            ("bench-writer", "Gavea", "haiku 5.5", "report.md"),
        ],
    ),
    extra(
        "release-notes",
        "Release notes",
        &[
            ("release-writer", "Jade", "sonnet 5.5", "notes.md"),
            ("release-checker", "Lotus", "haiku 5.5", "ok.json"),
        ],
    ),
    extra(
        "dependencies",
        "Dependencies",
        &[
            ("updater", "Pedra", "sonnet 5.5", "lock.diff"),
            ("dep-tester", "Safira", "codex", "tests.json"),
        ],
    ),
    extra(
        "branch-cleanup",
        "Branch cleanup",
        &[("cleaner", "Vale", "haiku 5.5", "list.md")],
    ),
];

const fn extra(id: &'static str, name: &'static str, agents: &'static [Member]) -> Cast {
    Cast {
        id,
        name,
        cell: (0, 0),
        agents,
        actions: &[],
        links: &[],
        last: 30,
        extra: true,
    }
}

fn cast(id: &str) -> &'static Cast {
    CAST.iter()
        .find(|cast| cast.id == id)
        .expect("a pipeline of the demonstration")
}

/// The generator of the prototype (`mulberry32`), so a week has the same rhythm in both.
struct Dice(u32);

impl Dice {
    fn new(seed: &str) -> Self {
        Self(seed.bytes().fold(2_166_136_261, |hash: u32, byte| {
            (hash ^ u32::from(byte)).wrapping_mul(16_777_619)
        }))
    }

    fn roll(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x6D2B_79F5);
        let a = self.0;
        let mut t = (a ^ (a >> 15)).wrapping_mul(1 | a);
        t = t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t)) ^ t;
        f64::from(t ^ (t >> 14)) / 4_294_967_296.0
    }

    /// Between `from` and `to` minutes.
    fn minutes(&mut self, from: f64, to: f64) -> Ms {
        ((from + self.roll() * (to - from)) * MINUTE as f64) as Ms
    }

    fn under(&mut self, chance: f64) -> bool {
        self.roll() < chance
    }

    fn pick<'a, T>(&mut self, list: &'a [T]) -> &'a T {
        let index = (self.roll() * list.len() as f64) as usize;
        &list[index.min(list.len() - 1)]
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Story {
    learn: bool,
    repair: bool,
    docs: bool,
    fail: bool,
    cancel: bool,
    quota: bool,
    hook: bool,
    /// Ferro asks Nuvem before it writes (`N72`).
    ask: bool,
    /// Bruma still waits for the developer.
    open: bool,
    /// Ferro still writes.
    writing: bool,
}

struct Week {
    runs: Vec<RunHistory>,
    large: bool,
    now: Ms,
}

fn tokens_a_minute(model: &str) -> u64 {
    match model {
        "opus 5.5" => 22_000,
        "sonnet 5.5" => 16_000,
        "codex" => 18_000,
        "gemini" => 15_000,
        _ => 7_000,
    }
}

impl Week {
    fn begin(
        &mut self,
        pipeline: &str,
        start: Ms,
        branch: &str,
        origin: Option<RunOrigin>,
    ) -> usize {
        let cast = cast(pipeline);
        let mut roster: Vec<String> = cast.agents.iter().map(|agent| agent.0.into()).collect();
        if pipeline == IMPLEMENTATION_PIPELINE && branch == ZOOM {
            roster.push("zoom-tests".into());
        }
        self.runs.push(RunHistory {
            id: format!("{pipeline}-{}", self.runs.len()),
            number: 0,
            pipeline_id: pipeline.into(),
            pipeline_name: cast.name.into(),
            branch: Some(branch.into()),
            status: SessionStatus::Completed,
            trigger_kind: if origin.is_some() {
                "domain_event"
            } else {
                "manual"
            }
            .into(),
            background: pipeline == "learning",
            title: None,
            error: None,
            start_ms: start,
            end_ms: None,
            agents: Vec::new(),
            roster,
            origin,
        });
        self.runs.len() - 1
    }

    fn agent(&mut self, run: usize, id: &str) -> &mut AgentHistory {
        let run = &mut self.runs[run];
        let known = run.agents.iter().position(|agent| agent.agent_id == id);
        let index = known.unwrap_or_else(|| {
            let cast = cast(&run.pipeline_id);
            let member = cast.agents.iter().find(|agent| agent.0 == id);
            let action = cast.actions.iter().find(|action| action.0 == id);
            let (name, model) = match (member, action) {
                (Some(member), _) => (member.1, Some(member.2.to_owned())),
                (None, Some(action)) => (action.1, None),
                // The agent only one branch has (`N49`).
                (None, None) => ("Iris", Some("sonnet 5.5".to_owned())),
            };
            run.agents.push(AgentHistory {
                agent_id: id.into(),
                name: name.into(),
                model,
                action: action.is_some(),
                ..Default::default()
            });
            run.agents.len() - 1
        });
        &mut run.agents[index]
    }

    fn turn(&mut self, run: usize, id: &str, from: Ms, to: Option<Ms>, end: TurnEnd, said: &str) {
        let pipeline = self.runs[run].pipeline_id.clone();
        let artifact = cast(&pipeline)
            .agents
            .iter()
            .find(|agent| agent.0 == id)
            .map_or("frames.json", |agent| agent.3);
        let agent = self.agent(run, id);
        agent.turns.push(AgentTurn {
            start_ms: from,
            end_ms: to,
            end,
        });
        agent.summary = Some(said.into());
        if end == TurnEnd::Failed {
            agent.error = Some(said.into());
        } else if end == TurnEnd::Done && !agent.action {
            agent.artifacts = vec![artifact.into()];
        }
        if let (Some(to), Some(model)) = (to, agent.model.clone()) {
            let used = tokens_a_minute(&model) * u64::try_from(to - from).unwrap_or(0) / 60_000;
            agent.tokens = Some(agent.tokens.unwrap_or_default() + used);
        }
    }

    fn done(&mut self, run: usize, id: &str, from: Ms, to: Ms, said: &str) {
        self.turn(run, id, from, Some(to), TurnEnd::Done, said);
    }

    fn wait(&mut self, run: usize, id: &str, from: Ms, to: Option<Ms>, wait: WaitFor) {
        self.agent(run, id).waits.push(AgentWait {
            start_ms: from,
            end_ms: to,
            wait,
        });
    }

    fn end(&mut self, run: usize, at: Ms, status: SessionStatus) {
        self.runs[run].end_ms = Some(at);
        self.runs[run].status = status;
    }

    fn from(&self, run: usize, agent: &str, kind: RunLinkKind, fired: Ms) -> Option<RunOrigin> {
        Some(RunOrigin {
            run_id: self.runs[run].id.clone(),
            agent_id: Some(agent.into()),
            kind,
            fired_ms: fired,
            returned_ms: None,
        })
    }

    fn feature(&mut self, start: Ms, branch: &str, title: &str, draft: bool) -> (usize, Ms) {
        let mut dice = Dice::new(&format!("f{start}"));
        let run = self.begin("create-feature", start, branch, None);
        self.runs[run].title = Some(title.into());
        let mut t = start;
        for _ in 0..2 {
            let asked = t + dice.minutes(3.0, 6.0);
            t = asked + dice.minutes(1.0, 5.0);
            self.wait(run, "feature-agent", asked, Some(t), WaitFor::Answer);
        }
        let wrote = t + dice.minutes(3.0, 5.0);
        let shown = wrote - 40 * SECOND;
        self.done(
            run,
            "visualizer",
            wrote - 130 * SECOND,
            shown,
            "Showed the draft",
        );
        let said = if draft {
            "Kept the draft; you go on later".to_owned()
        } else {
            format!("Wrote the feature: {title}")
        };
        self.done(run, "feature-agent", start, wrote, &said);
        if !draft {
            self.done(
                run,
                "save-feature",
                wrote,
                wrote + 8 * SECOND,
                "Saved it in the Forge",
            );
        }
        self.end(run, wrote + 10 * SECOND, SessionStatus::Completed);
        (run, wrote + 10 * SECOND)
    }

    fn security(&mut self, parent: usize, start: Ms, branch: &str, quota: bool) -> (usize, Ms) {
        let mut dice = Dice::new(&format!("s{start}"));
        let origin = self.from(parent, "code", RunLinkKind::Call, start - 15 * SECOND);
        let run = self.begin("security-review", start, branch, origin);
        let first = start + dice.minutes(2.5, 4.5);
        self.done(
            run,
            "security-reviewer",
            start,
            first,
            "Found nothing in the diff",
        );
        let second = if quota {
            let out = first + dice.minutes(0.5, 1.2);
            let back = out + dice.minutes(16.0, 24.0);
            self.wait(run, "second-reviewer", out, Some(back), WaitFor::Quota);
            back + dice.minutes(1.5, 3.0)
        } else {
            first + dice.minutes(1.5, 3.5)
        };
        self.done(run, "second-reviewer", first, second, "Agrees: no findings");
        let last = second + dice.minutes(0.6, 1.4);
        self.done(
            run,
            "summary-writer",
            second,
            last,
            "Joined the notes: no findings",
        );
        let end = last + 4 * SECOND;
        self.end(run, end, SessionStatus::Completed);
        if let Some(origin) = &mut self.runs[run].origin {
            origin.returned_ms = Some(end);
        }
        (run, end)
    }

    /// The question of one agent to another: a run of its own (`N72`, `F28-Q74`).
    fn question(&mut self, parent: usize, at: Ms, branch: &str) -> Ms {
        let mut dice = Dice::new(&format!("q{at}"));
        let origin = self.from(parent, "code", RunLinkKind::Consultation, at);
        let run = self.begin(IMPLEMENTATION_PIPELINE, at + 4 * SECOND, branch, origin);
        let end = at + dice.minutes(0.7, 1.6);
        self.runs[run].roster = vec!["specifier".into()];
        self.runs[run].title = Some("Does the contract change?".into());
        self.done(
            run,
            "specifier",
            at + 4 * SECOND,
            end,
            "Answered: the contract stays",
        );
        self.end(run, end, SessionStatus::Completed);
        if let Some(origin) = &mut self.runs[run].origin {
            origin.returned_ms = Some(end + 2 * SECOND);
        }
        end + 2 * SECOND
    }

    fn implement(&mut self, start: Ms, branch: &str, story: Story, parent: Option<(usize, Ms)>) {
        let mut dice = Dice::new(&format!("i{start}{branch}"));
        let origin = parent
            .and_then(|(run, fired)| self.from(run, "feature-agent", RunLinkKind::Emit, fired));
        let run = self.begin(IMPLEMENTATION_PIPELINE, start, branch, origin);
        self.runs[run].title = Some(
            match branch {
                ZOOM => "Zoom of the canvas in two levels",
                QUOTA => "Try again after the quota comes back",
                _ => "Interface fix with a test",
            }
            .into(),
        );
        let sorted = start + dice.minutes(1.5, 3.5);
        self.done(
            run,
            "intake",
            start,
            sorted,
            "Sorted the request: a fix and a test",
        );
        let planned = sorted + dice.minutes(3.5, 7.5);
        self.done(
            run,
            "specifier",
            sorted,
            planned,
            "Wrote plan.json with 4 tasks",
        );
        if story.writing {
            self.turn(
                run,
                "code",
                planned,
                None,
                TurnEnd::Running,
                "writes the code of the plan",
            );
            self.runs[run].status = SessionStatus::Running;
            return;
        }
        let mut began = planned;
        let length = dice.minutes(7.0, 15.0);
        if story.cancel {
            let stopped = planned + length / 2;
            self.turn(
                run,
                "code",
                planned,
                Some(stopped),
                TurnEnd::Cancelled,
                "Stopped halfway: you cancelled the run",
            );
            self.end(run, stopped, SessionStatus::Cancelled);
            return;
        }
        if story.ask {
            let asked = planned + length * 2 / 5;
            let answer = self.question(run, asked, branch);
            self.done(
                run,
                "code",
                planned,
                asked,
                "Asked Nuvem about the contract",
            );
            self.wait(run, "code", asked, Some(answer), WaitFor::Call);
            began = answer;
        }
        let wrote = began + length - (if story.ask { length * 2 / 5 } else { 0 });
        let files = dice.pick(&["3 files", "2 files", "4 files"]);
        self.done(
            run,
            "code",
            began,
            wrote,
            &format!("Wrote {files} of the plan"),
        );
        let (_, reviewed) = self.security(run, wrote + 15 * SECOND, branch, story.quota);
        let seen = wrote + dice.minutes(3.0, 6.0);
        self.done(
            run,
            "visual-tests",
            wrote,
            seen,
            "Checked 14 screens with the visual driver",
        );
        let mut zoomed = wrote;
        if branch == ZOOM {
            zoomed = wrote + dice.minutes(4.0, 7.0);
            self.done(
                run,
                "zoom-tests",
                wrote,
                zoomed,
                "Checked the zoom frame by frame",
            );
        }
        if story.fail {
            let why = "3 tests of canvas_zoom broke";
            let first = wrote + dice.minutes(4.0, 6.5);
            self.turn(run, "tests", wrote, Some(first), TurnEnd::Failed, why);
            let fixed = first + dice.minutes(3.0, 6.0);
            self.done(
                run,
                "code",
                first,
                fixed,
                "Tried to fix the tests of the zoom",
            );
            let again = fixed + dice.minutes(3.0, 5.0);
            self.turn(run, "tests", fixed, Some(again), TurnEnd::Failed, why);
            self.end(run, again, SessionStatus::Failed);
            self.runs[run].error = Some(why.into());
            return;
        }
        let tested = wrote + dice.minutes(4.0, 7.5);
        self.done(run, "tests", wrote, tested, "226 tests, every one passed");
        let ready = tested.max(seen).max(zoomed).max(reviewed);
        let called = ready + dice.minutes(2.5, 5.0);
        let presented = called + dice.minutes(0.8, 1.6);
        self.done(
            run,
            "visualizer",
            called,
            presented,
            "Presented the checkpoint",
        );
        if story.open {
            self.done(
                run,
                "reviewer",
                ready,
                called,
                "Reviewed the diff: 1 reservation",
            );
            self.wait(run, "reviewer", called, None, WaitFor::Review);
            self.runs[run].status = SessionStatus::NeedsYou;
            return;
        }
        let approved = called + dice.minutes(1.5, 16.0);
        self.done(
            run,
            "reviewer",
            ready,
            called,
            "Reviewed the diff: approved",
        );
        self.wait(run, "reviewer", called, Some(approved), WaitFor::Review);
        self.done(
            run,
            "commit",
            approved,
            approved + 3 * SECOND,
            "Passed the files on",
        );
        self.end(run, approved + 6 * SECOND, SessionStatus::Completed);
        self.commit(
            approved + 9 * SECOND,
            branch,
            story,
            Some((run, approved + 3 * SECOND)),
        );
        if story.learn {
            self.learn(run, approved + 6 * SECOND, branch);
        }
    }

    fn commit(&mut self, start: Ms, branch: &str, story: Story, parent: Option<(usize, Ms)>) {
        let mut dice = Dice::new(&format!("c{start}"));
        let origin =
            parent.and_then(|(run, fired)| self.from(run, "commit", RunLinkKind::Emit, fired));
        let run = self.begin("commit", start, branch, origin);
        let wrote = start + dice.minutes(0.4, 1.1);
        self.done(
            run,
            "message-writer",
            start,
            wrote,
            "Wrote the message from the diff",
        );
        let mut committed = wrote + 6 * SECOND;
        if story.hook {
            let failed = wrote + 5 * SECOND;
            self.turn(
                run,
                "git-commit",
                wrote,
                Some(failed),
                TurnEnd::Failed,
                "The pre-commit hook failed (cargo fmt)",
            );
            let fixed = failed + dice.minutes(1.0, 2.5);
            self.done(
                run,
                "hook-fixer",
                failed,
                fixed,
                "Ran cargo fmt without skipping the hook",
            );
            committed = fixed + 6 * SECOND;
            self.done(
                run,
                "git-commit",
                fixed,
                committed,
                "Committed in your name",
            );
        } else {
            self.done(
                run,
                "git-commit",
                wrote,
                committed,
                "Committed in your name",
            );
        }
        let end = committed + 3 * SECOND;
        self.end(run, end, SessionStatus::Completed);
        if branch != MAIN {
            self.pull_request(run, end + dice.minutes(0.2, 0.5), committed, branch);
        }
        if self.large {
            self.simple("lint", end + 20 * SECOND, branch, false, Some((run, end)));
        }
        if story.repair {
            let fired = end + dice.minutes(0.4, 1.0);
            let start = fired + dice.minutes(0.5, 2.0);
            self.repair(start, branch, story.docs, Some((run, fired)), false);
        }
    }

    fn pull_request(&mut self, parent: usize, start: Ms, fired: Ms, branch: &str) {
        let mut dice = Dice::new(&format!("p{start}"));
        let origin = self.from(parent, "git-commit", RunLinkKind::Emit, fired);
        let run = self.begin("pr", start, branch, origin);
        let wrote = start + dice.minutes(1.0, 2.2);
        self.done(
            run,
            "pr-writer",
            start,
            wrote,
            "Wrote the summary of the pull request",
        );
        let opened = wrote + 10 * SECOND;
        self.done(run, "open-pr", wrote, opened, "Opened the pull request");
        let passed = wrote + dice.minutes(3.0, 8.0);
        self.done(run, "wait-checks", opened, passed, "Every check passed");
        self.end(run, passed + 3 * SECOND, SessionStatus::Completed);
        if self.large {
            self.simple(
                "pr-review",
                passed + 33 * SECOND,
                branch,
                false,
                Some((run, opened)),
            );
        }
    }

    fn repair(
        &mut self,
        start: Ms,
        branch: &str,
        docs: bool,
        parent: Option<(usize, Ms)>,
        open: bool,
    ) {
        let mut dice = Dice::new(&format!("r{start}"));
        let origin =
            parent.and_then(|(run, fired)| self.from(run, "git-commit", RunLinkKind::Emit, fired));
        let run = self.begin("star-repair", start, branch, origin);
        if open {
            self.turn(
                run,
                "repairer",
                start,
                None,
                TurnEnd::Running,
                "rewrites the stale Stars",
            );
            self.runs[run].status = SessionStatus::Running;
            return;
        }
        let wrote = start + dice.minutes(2.5, 6.0);
        self.done(run, "repairer", start, wrote, "Rewrote 4 stale Stars");
        let checked = wrote + dice.minutes(1.0, 2.5);
        self.done(
            run,
            "star-checker",
            wrote,
            checked,
            "Checked the Stars against the code",
        );
        self.end(run, checked + 3 * SECOND, SessionStatus::Completed);
        if docs {
            let start = checked + dice.minutes(0.3, 1.0);
            self.docs(start, branch, Some((run, checked)));
        }
    }

    fn docs(&mut self, start: Ms, branch: &str, parent: Option<(usize, Ms)>) {
        let mut dice = Dice::new(&format!("d{start}"));
        let origin = parent
            .and_then(|(run, fired)| self.from(run, "star-checker", RunLinkKind::Emit, fired));
        let run = self.begin("docs-sync", start, branch, origin);
        let wrote = start + dice.minutes(2.0, 5.0);
        self.done(run, "docs-writer", start, wrote, "Updated the public docs");
        let checked = wrote + dice.minutes(1.0, 2.0);
        self.done(
            run,
            "docs-checker",
            wrote,
            checked,
            "Checked the links and the tone",
        );
        let end = checked + 3 * SECOND;
        self.end(run, end, SessionStatus::Completed);
        if self.large && dice.under(0.5) {
            self.simple(
                "translation",
                end + 40 * SECOND,
                branch,
                false,
                Some((run, end)),
            );
        }
    }

    fn learn(&mut self, parent: usize, fired: Ms, branch: &str) {
        let mut dice = Dice::new(&format!("l{fired}"));
        let origin = self.from(parent, "reviewer", RunLinkKind::Emit, fired);
        let run = self.begin("learning", fired, branch, origin);
        let began = fired + dice.minutes(2.0, 11.0);
        let learned = began + dice.minutes(2.0, 4.5);
        self.done(run, "learner", began, learned, "Kept 3 lessons of the run");
        self.done(
            run,
            "save-to-sky",
            learned,
            learned + 6 * SECOND,
            "Saved them as Stars",
        );
        self.end(run, learned + 8 * SECOND, SessionStatus::Completed);
    }

    fn simple(
        &mut self,
        pipeline: &str,
        start: Ms,
        branch: &str,
        fail: bool,
        parent: Option<(usize, Ms)>,
    ) {
        let mut dice = Dice::new(&format!("{pipeline}{start}"));
        let origin = parent.and_then(|(run, fired)| {
            let agent = self.runs[run].agents.last()?.agent_id.clone();
            self.from(run, &agent, RunLinkKind::Emit, fired)
        });
        let run = self.begin(pipeline, start, branch, origin);
        let long = matches!(pipeline, "night-tests" | "benchmarks" | "dependencies");
        let mut t = start;
        let agents = cast(pipeline).agents;
        for (index, agent) in agents.iter().enumerate() {
            let length = if long && index == 0 {
                dice.minutes(10.0, 26.0)
            } else {
                dice.minutes(1.0, 5.0)
            };
            let failed = fail && index + 1 == agents.len();
            let end = if failed {
                TurnEnd::Failed
            } else {
                TurnEnd::Done
            };
            let said = if failed {
                "The CLI ended halfway"
            } else {
                "Finished its step"
            };
            self.turn(run, agent.0, t, Some(t + length), end, said);
            t += length;
        }
        let status = if fail {
            SessionStatus::Failed
        } else {
            SessionStatus::Completed
        };
        self.end(run, t + 2 * SECOND, status);
    }

    /// `hour` of the day `days` ago.
    fn at(&self, days: i64, hour: f64) -> Ms {
        let mut day = day_start(self.now);
        for _ in 0..days {
            day = day_start(day - 1);
        }
        (day + (hour * HOUR as f64) as Ms).min(next_day(day))
    }

    fn today(&mut self) {
        let ago = |minutes: i64| self.now - minutes * MINUTE;
        let (long, commit, feature, repair, live) = (ago(205), ago(131), ago(88), ago(9), ago(16));
        let chain = Story {
            learn: true,
            repair: true,
            docs: true,
            ask: true,
            ..Default::default()
        };
        self.implement(long, MAIN, chain, None);
        self.commit(commit, MAIN, Story::default(), None);
        let (parent, saved) = self.feature(feature, MAIN, "Pulsations as lanes of pulses", false);
        let open = Story {
            open: true,
            ..Default::default()
        };
        self.implement(saved + 20 * SECOND, MAIN, open, Some((parent, saved)));
        self.repair(repair, MAIN, false, None, true);
        let writing = Story {
            writing: true,
            ..Default::default()
        };
        self.implement(live, MAIN, writing, None);
    }

    fn quiet_week(&mut self) {
        let learn = Story {
            learn: true,
            ..Default::default()
        };
        let repair = Story {
            repair: true,
            ..Default::default()
        };
        let docs = Story {
            docs: true,
            ..repair
        };
        let fail = Story {
            fail: true,
            ..Default::default()
        };
        self.implement(self.at(6, 10.1), MAIN, learn, None);
        let (feature, saved) = self.feature(
            self.at(6, 15.0),
            ZOOM,
            "Two zoom levels in the canvas",
            false,
        );
        self.implement(saved + 25 * SECOND, ZOOM, repair, Some((feature, saved)));
        self.commit(self.at(6, 18.3), ZOOM, Story::default(), None);
        self.implement(
            self.at(5, 9.8),
            MAIN,
            Story {
                quota: true,
                ..learn
            },
            None,
        );
        self.implement(self.at(5, 14.3), QUOTA, docs, None);
        self.commit(self.at(5, 18.0), MAIN, Story::default(), None);
        self.implement(self.at(4, 11.2), ZOOM, Story { ask: true, ..learn }, None);
        self.commit(self.at(4, 12.5), ZOOM, Story::default(), None);
        let cancel = Story {
            cancel: true,
            ..Default::default()
        };
        self.implement(self.at(4, 16.5), MAIN, cancel, None);
        self.docs(self.at(4, 18.5), MAIN, None);
        self.implement(self.at(3, 10.0), ZOOM, fail, None);
        let (feature, saved) = self.feature(
            self.at(3, 12.9),
            MAIN,
            "Order the sidebar by attention",
            false,
        );
        let all = Story {
            learn: true,
            ..docs
        };
        self.implement(saved + 20 * SECOND, MAIN, all, Some((feature, saved)));
        self.repair(self.at(3, 17.0), MAIN, true, None, false);
        self.implement(self.at(2, 9.5), ZOOM, fail, None);
        self.feature(
            self.at(2, 11.0),
            ZOOM,
            "Shortcut to centre the canvas",
            true,
        );
        self.implement(self.at(2, 15.2), QUOTA, learn, None);
        let hook = Story {
            hook: true,
            ..Default::default()
        };
        self.commit(self.at(2, 17.7), MAIN, hook, None);
        self.implement(self.at(1, 10.3), ZOOM, fail, None);
        self.commit(self.at(1, 11.7), QUOTA, Story::default(), None);
        self.implement(
            self.at(1, 14.0),
            MAIN,
            Story {
                repair: true,
                ..learn
            },
            None,
        );
        self.repair(self.at(1, 16.0), MAIN, false, None, false);
        self.implement(self.at(1, 17.5), ZOOM, learn, None);
        self.today();
    }

    fn busy_week(&mut self) {
        let mut dice = Dice::new("9137");
        let branches = [MAIN, MAIN, ZOOM, QUOTA];
        for day in (1..=6).rev() {
            for index in 0..(13 + (dice.roll() * 4.0) as usize) {
                let start = self.at(day, 8.0 + dice.roll() * 12.0);
                let branch = *dice.pick(&branches);
                let story = Story {
                    learn: dice.under(0.5),
                    repair: dice.under(0.4),
                    docs: dice.under(0.5),
                    fail: dice.under(if branch == ZOOM { 0.35 } else { 0.06 }),
                    cancel: dice.under(0.04),
                    quota: dice.under(0.06),
                    hook: dice.under(0.1),
                    ask: dice.under(0.15),
                    ..Default::default()
                };
                if dice.under(0.25) {
                    let before = start - 24 * MINUTE;
                    let title = format!("Feature {}", index + 1);
                    let (feature, saved) = self.feature(before, branch, &title, false);
                    self.implement(saved + 20 * SECOND, branch, story, Some((feature, saved)));
                } else {
                    self.implement(start, branch, story, None);
                }
            }
            for _ in 0..5 {
                let story = Story {
                    hook: dice.under(0.15),
                    repair: dice.under(0.2),
                    ..Default::default()
                };
                let start = self.at(day, 9.0 + dice.roll() * 11.0);
                let branch = *dice.pick(&branches);
                self.commit(start, branch, story, None);
            }
            let start = self.at(day, 9.0 + dice.roll() * 10.0);
            self.repair(start, MAIN, dice.under(0.5), None, false);
            self.simple(
                "night-tests",
                self.at(day, 3.0),
                MAIN,
                dice.under(0.15),
                None,
            );
            self.simple("benchmarks", self.at(day, 2.0), MAIN, false, None);
            self.simple("dependencies", self.at(day, 7.5), MAIN, false, None);
            self.simple("release-notes", self.at(day, 18.5), MAIN, false, None);
            self.simple("branch-cleanup", self.at(day, 19.0), MAIN, false, None);
        }
        self.today();
    }

    fn finish(mut self) -> PulseHistory {
        for cast in CAST {
            let mut own: Vec<usize> = (0..self.runs.len())
                .filter(|run| self.runs[*run].pipeline_id == cast.id)
                .collect();
            own.sort_by_key(|run| self.runs[*run].start_ms);
            let last = cast.last.max(own.len() as u64);
            for (index, run) in own.iter().rev().enumerate() {
                self.runs[*run].number = last - index as u64;
            }
        }
        // The two the demonstration opens have a name of their own.
        for (id, status) in [
            (WAITING, SessionStatus::NeedsYou),
            (LIVE, SessionStatus::Running),
        ] {
            let found = self.runs.iter().position(|run| {
                run.pipeline_id == IMPLEMENTATION_PIPELINE
                    && run.end_ms.is_none()
                    && run.status == status
            });
            if let Some(found) = found {
                let old = std::mem::replace(&mut self.runs[found].id, id.into());
                for run in &mut self.runs {
                    if let Some(origin) = run.origin.as_mut().filter(|o| o.run_id == old) {
                        origin.run_id = id.into();
                    }
                }
            }
        }
        for run in &mut self.runs {
            run.agents.sort_by_key(|agent| {
                let first = agent.turns.first().map(|turn| turn.start_ms);
                first.unwrap_or(Ms::MAX)
            });
            for agent in &mut run.agents {
                agent.turns.sort_by_key(|turn| turn.start_ms);
            }
        }
        self.runs.sort_by_key(|run| run.start_ms);
        PulseHistory {
            runs: self.runs,
            truncated: false,
        }
    }
}

/// The last seven days, as the prototype tells them, or 16 pipelines with about 600 runs.
pub(crate) fn history(now: Ms, large: bool) -> PulseHistory {
    let mut week = Week {
        runs: Vec::new(),
        large,
        now,
    };
    if large {
        week.busy_week();
    } else {
        week.quiet_week();
    }
    // Nothing the demonstration draws is in the future.
    week.runs.retain(|run| run.start_ms <= now);
    for run in &mut week.runs {
        run.agents.retain_mut(|agent| {
            agent.turns.retain(|turn| turn.start_ms <= now);
            agent.waits.retain(|wait| wait.start_ms <= now);
            !agent.turns.is_empty()
        });
    }
    week.finish()
}

/// The developer approves in the demonstration: the pulse goes on and grows (`N204`).
pub(crate) fn approve(history: &mut PulseHistory, run: &str, now: Ms) -> bool {
    let commits = history
        .runs
        .iter()
        .filter(|run| run.pipeline_id == "commit")
        .map(|run| run.number);
    let number = commits.max().unwrap_or_default() + 1;
    let Some(waiting) = history.runs.iter_mut().find(|known| known.id == run) else {
        return false;
    };
    for wait in waiting.agents.iter_mut().flat_map(|agent| &mut agent.waits) {
        wait.end_ms.get_or_insert(now);
    }
    waiting.status = SessionStatus::Completed;
    waiting.end_ms = Some(now);
    let branch = waiting.branch.clone().unwrap_or_else(|| MAIN.into());
    let mut week = Week {
        runs: Vec::new(),
        large: false,
        now,
    };
    let origin = RunOrigin {
        run_id: run.into(),
        agent_id: Some("reviewer".into()),
        kind: RunLinkKind::Emit,
        fired_ms: now,
        returned_ms: None,
    };
    let commit = week.begin("commit", now, &branch, Some(origin));
    week.turn(
        commit,
        "message-writer",
        now,
        None,
        TurnEnd::Running,
        "writes the message from the diff",
    );
    let mut next = week.runs.remove(0);
    next.id = format!("commit-after-{run}");
    next.number = number;
    next.status = SessionStatus::Running;
    history.runs.push(next);
    true
}

// ------------------------------------------------------------------ the pipelines of the map

fn file(cast: &Cast, links_in: &[InterPipelineArrow]) -> PipelineFileV1 {
    let agents = cast
        .agents
        .iter()
        .map(|(id, name, model, _)| {
            let backend = if *model == "codex" { "codex" } else { "claude" };
            let checkpoint = *id == "reviewer";
            let asks: &[&str] = if *id == "code" { &["specifier"] } else { &[] };
            mk_agent(id, name, backend, model, "", &[], checkpoint, None, asks)
        })
        .collect();
    let mut links: Vec<_> = cast
        .links
        .iter()
        .map(|(from, to, artifact)| mk_link(from, to, LinkKind::Forward, Some(artifact)))
        .collect();
    if links.is_empty() {
        links = cast
            .agents
            .windows(2)
            .map(|pair| mk_link(pair[0].0, pair[1].0, LinkKind::Forward, Some(pair[0].3)))
            .collect();
    }
    let id = |raw: &str| AgentId::try_from(raw.to_owned()).expect("a demonstration id is valid");
    let actions = cast
        .actions
        .iter()
        .map(|(action, _, kind)| ActionNodeV1 {
            id: id(action),
            action: *kind,
            base_branch: None,
            linked_issue: None,
            timeout_minutes: None,
        })
        .collect();
    let mut file = build_simple_pipeline_file(
        cast.name,
        agents,
        links,
        actions,
        vec![id(cast.agents[0].0)],
        Vec::new(),
    );
    let sources: Vec<String> = links_in
        .iter()
        .filter(|link| link.to_pipeline_id == cast.id)
        .map(|link| link.from_pipeline_id.clone())
        .collect();
    if !sources.is_empty() {
        file.input.trigger = PortTrigger::Pipelines {
            sources,
            join: Default::default(),
        };
    } else if cast.extra {
        file.input.trigger = PortTrigger::Schedule {
            schedule: ScheduleV1 {
                at: "03:00".into(),
                days: Vec::new(),
                time_zone: None,
                tolerance_minutes: 60,
                precheck: None,
            },
        };
    }
    file
}

/// The pipelines of the demonstration, in the places the prototype gives them on the map.
pub(crate) fn tiles(
    large: bool,
) -> (
    Vec<PipelineTileEntry>,
    Vec<InterPipelineArrow>,
    PipelinesLocalLayout,
) {
    let link = |from: &str, to: &str, label: &str, both: bool| InterPipelineArrow {
        from_pipeline_id: from.into(),
        to_pipeline_id: to.into(),
        label: label.into(),
        bidirectional: both,
    };
    let mut links = vec![
        link(
            "create-feature",
            IMPLEMENTATION_PIPELINE,
            "feature created",
            false,
        ),
        link(
            IMPLEMENTATION_PIPELINE,
            "security-review",
            "diff ⇄ opinion",
            true,
        ),
        link(IMPLEMENTATION_PIPELINE, "commit", "files + message", false),
        link(IMPLEMENTATION_PIPELINE, "learning", "history", false),
        link("commit", "pr", "commit done", false),
        link("commit", "star-repair", "stale Stars", false),
        link("star-repair", "docs-sync", "Stars repaired", false),
    ];
    if large {
        links.push(link("commit", "lint", "commit done", false));
        links.push(link("pr", "pr-review", "PR opened", false));
        links.push(link("docs-sync", "translation", "docs changed", false));
    }
    let mut layout = PipelinesLocalLayout::default();
    let mut tiles: Vec<PipelineTileEntry> = Vec::new();
    for (index, cast) in CAST.iter().filter(|cast| large || !cast.extra).enumerate() {
        let cell = if cast.extra {
            (index % 3, 3 + (index - 8) / 3)
        } else {
            cast.cell
        };
        layout.tile_cells.insert(cast.id.into(), cell);
        tiles.push(PipelineTileEntry::shown(
            cast.id,
            cast.name,
            GridTileKind::DefaultPipeline,
            Some(file(cast, &links)),
        ));
    }
    let drawing = crate::pipelines_v4::demo::tiles()
        .into_iter()
        .filter(|tile| tile.kind == GridTileKind::ArchitectureDrawing);
    for tile in drawing {
        layout.tile_cells.insert(tile.id.clone(), (0, 2));
        tiles.push(tile);
    }
    (tiles, links, layout)
}

impl PipelineTileEntry {
    /// A tile of the demonstration without a run of its own on `Pipelines`.
    fn shown(id: &str, title: &str, kind: GridTileKind, file: Option<PipelineFileV1>) -> Self {
        use ikore_core::pipeline_files::registry::{DefinitionState, DefinitionStorage};
        Self {
            id: id.into(),
            title: title.into(),
            kind,
            storage: DefinitionStorage::App,
            state: DefinitionState::Valid,
            content_sha256: String::new(),
            urgency: TileUrgency::Idle,
            header_badge: String::new(),
            changed_on_branch: false,
            is_default_copy: false,
            fixed: false,
            file,
            problems: Vec::new(),
            node_runtime: Default::default(),
            executions: Vec::new(),
            drawing: None::<Arc<_>>,
        }
    }
}
