//! The offline demonstration of the `Pipelines` screen: the projects, pipelines, drawing, runs
//! and terminals of `Prototipo-v4-Pipelines.html`, so the app and the approved prototype are
//! compared with the same content (`4.6.7`). It only feeds the interface: no project is opened,
//! no command line starts and no model is called (`F28-C4-D10`).

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use chrono::{Duration, SecondsFormat, Utc};
use gpui::Context;
use ikore_contracts::custom_pipeline::StepTransport;
use ikore_contracts::identity::AgentId;
use ikore_contracts::pipeline_file::{
    ActionNodeKind, ActionNodeV1, AgentBlockV1, AgentLinkV1, AllowedCommandV1, LinkKind,
    PipelineFileV1,
};
use ikore_core::companion_drawings::{
    CanvasElementKindV1, CanvasElementV1, CanvasSceneV1, CanvasSemanticColor, CanvasStrokeStyle,
};
use ikore_core::host::resources::{
    DetailedResourceSnapshot, LightResourceSnapshot, MemoryMetric, OwnerKind, OwnerResourceUsage,
    ResourceBand, SystemMemory,
};
use ikore_core::persistence_service::{
    EditableCandidate, Project, ProjectSessions, PulsationStage, SessionAgent, SessionEntry,
    SessionKind, SessionRun, SessionStatus, StagedCandidateFile,
};
use ikore_core::pipeline_files::registry::{DefinitionState, DefinitionStorage};
use ikore_core::terminals::{
    AgentExecutionMode, CliBackend, CliModelSelectionSource, ExecutionOrigin,
    FreeFormTerminalSnapshot, SessionPolicy, SessionSlot, TerminalEvent, TerminalEventKind,
    TerminalRun, TerminalRunStatus, TerminalSlot, TerminalsSnapshot, ThinkingLevel,
};

use super::actions::{mk_agent, mk_link};
use super::{
    ExecutionTabItem, GridTileKind, InterPipelineArrow, NodeRuntimeView, PipelineTileEntry,
    PipelinesLocalLayout, TerminalTileEntry, TileUrgency, build_simple_pipeline_file,
};
use crate::agents::AgentsDashboardSnapshot;
use crate::app_model::AppModel;
use crate::projects_sidebar::SidebarBranchEntry;

pub(crate) const PROJECT: &str = "proj-ikore";
pub(crate) const RUN: &str = "exec-43";

const MINUTE: i64 = 1;
const HOUR: i64 = 60;
const DAY: i64 = 24 * HOUR;

fn ago(minutes: i64) -> String {
    (Utc::now() - Duration::minutes(minutes)).to_rfc3339_opts(SecondsFormat::Secs, true)
}

// ------------------------------------------------------------------ projects and runs

struct Run {
    id: &'static str,
    title: &'static str,
    number: u64,
    status: SessionStatus,
    /// Name and role of who has the turn, with the model.
    turns: &'static [(&'static str, &'static str, &'static str)],
    started: i64,
    ended: Option<i64>,
    until: Option<i64>,
}

impl Run {
    fn entry(&self) -> SessionEntry {
        SessionEntry {
            kind: if self.title == "Implementation" {
                SessionKind::Pulsation
            } else {
                SessionKind::Pipeline
            },
            id: self.id.into(),
            title: self.title.into(),
            detail: self.title.to_lowercase().replace(' ', "-"),
            state: self.status.state(),
            status: self.status,
            pinned: false,
            updated_at: ago(self.ended.unwrap_or(self.started)),
            run: Some(SessionRun {
                number: self.number,
                pipeline_id: Some(self.title.to_lowercase().replace(' ', "-")),
                branch: None,
                agents: self
                    .turns
                    .iter()
                    .map(|(name, role, model)| SessionAgent {
                        id: (*role).into(),
                        name: Some((*name).into()),
                        model: Some((*model).into()),
                    })
                    .collect(),
                started_at: ago(self.started),
                finished_at: self.ended.map(ago),
                waiting_until: self.until.map(|minutes| ago(-minutes)),
                background: false,
            }),
        }
    }
}

fn project(id: &str, name: &str, runs: &[Run]) -> ProjectSessions {
    let sessions: Vec<SessionEntry> = runs.iter().map(Run::entry).collect();
    ProjectSessions {
        state: sessions
            .iter()
            .map(|session| session.state)
            .filter(|state| {
                use ikore_core::persistence_service::SessionState::{Running, Waiting};
                matches!(state, Running | Waiting)
            })
            .max()
            .unwrap_or(ikore_core::persistence_service::SessionState::Idle),
        project: Project {
            id: id.into(),
            name: name.into(),
            workspace_path: format!("C:/offline-fixture/{name}"),
            is_archived: false,
            created_at: ago(60 * DAY),
            updated_at: ago(MINUTE),
            last_opened_at: (id == PROJECT).then(|| ago(MINUTE)),
        },
        sessions,
    }
}

/// The three projects of the prototype, with their branches.
pub(crate) fn projects() -> (Vec<ProjectSessions>, Vec<(String, Vec<SidebarBranchEntry>)>) {
    use SessionStatus::{Cancelled, Completed, Failed, NeedsYou, Running, WaitingQuota};
    let run = |id, title, number, status, turns, started, ended| Run {
        id,
        title,
        number,
        status,
        turns,
        started,
        ended,
        until: None,
    };
    let ikore = [
        run(
            "exec-17",
            "Create feature",
            17,
            NeedsYou,
            &[("Ambar", "feature-agent", "opus 5.5")],
            22 * MINUTE,
            None,
        ),
        run(
            "exec-3",
            "Self-improvement",
            3,
            NeedsYou,
            &[("Seixo", "reviewer", "sonnet 5.5")],
            2 * HOUR + 58,
            None,
        ),
        run(
            RUN,
            "Implementation",
            43,
            Running,
            &[
                ("Lince", "tests", "codex"),
                ("Vidro", "tests", "sonnet 5.5"),
            ],
            18 * MINUTE,
            None,
        ),
        run(
            "exec-57",
            "Commit",
            57,
            Completed,
            &[],
            HOUR + 2,
            Some(HOUR),
        ),
        run(
            "exec-41",
            "Implementation",
            41,
            Completed,
            &[],
            DAY + 34,
            Some(DAY),
        ),
        run(
            "exec-4",
            "Security review",
            4,
            Completed,
            &[],
            DAY + 50,
            Some(DAY + 40),
        ),
        run(
            "exec-12",
            "PR",
            12,
            Completed,
            &[],
            2 * DAY + 20,
            Some(2 * DAY),
        ),
    ];
    let store = [
        run(
            "exec-store-12",
            "Implementation",
            12,
            NeedsYou,
            &[("Breu", "reviewer", "sonnet 5.5")],
            HOUR + 11,
            None,
        ),
        run(
            "exec-store-5",
            "Nightly tests",
            5,
            Failed,
            &[("Fagulha", "tests", "gemini")],
            11 * HOUR,
            Some(10 * HOUR),
        ),
        Run {
            until: Some(42),
            ..run(
                "exec-store-31",
                "PR review",
                31,
                WaitingQuota,
                &[("Trevo", "reviewer", "sonnet 5.5")],
                19 * MINUTE,
                None,
            )
        },
        run(
            "exec-store-30",
            "Commit",
            30,
            Completed,
            &[],
            DAY + 9,
            Some(DAY + 8),
        ),
        run(
            "exec-store-11",
            "Implementation",
            11,
            Completed,
            &[],
            DAY + 60,
            Some(DAY + 10),
        ),
    ];
    let docs = [
        run(
            "exec-docs-9",
            "Sync docs",
            9,
            Running,
            &[("Orvalho", "docs", "sonnet 5.5")],
            7 * MINUTE,
            None,
        ),
        run(
            "exec-docs-2",
            "Implementation",
            2,
            Cancelled,
            &[],
            DAY + 40,
            Some(DAY),
        ),
        run(
            "exec-docs-3",
            "Implementation",
            3,
            Completed,
            &[],
            3 * HOUR + 14,
            Some(3 * HOUR),
        ),
    ];
    let ids = |runs: &[Run]| runs.iter().map(|run| run.id.to_owned()).collect::<Vec<_>>();
    let branch =
        |name: &str, active: bool, note: Option<&str>, runs: Vec<String>| SidebarBranchEntry {
            name: name.into(),
            active,
            note: note.map(str::to_owned),
            execution_ids: runs,
        };
    let same = Some("same pipelines");
    let branches = vec![
        (
            PROJECT.to_owned(),
            vec![
                branch("main", true, None, ids(&ikore)),
                branch(
                    "feat/canvas-zoom",
                    false,
                    Some("1 pipeline changed"),
                    vec![],
                ),
                branch("fix/quota-retry", false, same, vec![]),
            ],
        ),
        (
            "proj-store".to_owned(),
            vec![
                branch("develop", true, None, ids(&store)),
                branch("main", false, same, vec![]),
            ],
        ),
        (
            "proj-docs".to_owned(),
            vec![branch("main", true, None, ids(&docs))],
        ),
    ];
    (
        vec![
            project(PROJECT, "ikore", &ikore),
            project("proj-store", "loja-api", &store),
            project("proj-docs", "docs-site", &docs),
        ],
        branches,
    )
}

// ------------------------------------------------------------------ pipelines

struct Who {
    id: &'static str,
    name: &'static str,
    backend: &'static str,
    model: &'static str,
    does: &'static str,
}

const fn who(
    id: &'static str,
    name: &'static str,
    backend: &'static str,
    model: &'static str,
    does: &'static str,
) -> Who {
    Who {
        id,
        name,
        backend,
        model,
        does,
    }
}

impl Who {
    fn reads(&self) -> AgentBlockV1 {
        mk_agent(
            self.id,
            self.name,
            self.backend,
            self.model,
            self.does,
            &[],
            false,
            None,
            &[],
        )
    }

    fn reviews(&self) -> AgentBlockV1 {
        AgentBlockV1 {
            checkpoint: Some(Default::default()),
            ..self.reads()
        }
    }

    fn writes(&self, folders: &[&str], rounds: Option<u8>, asks: &[&str]) -> AgentBlockV1 {
        mk_agent(
            self.id,
            self.name,
            self.backend,
            self.model,
            self.does,
            folders,
            false,
            rounds,
            asks,
        )
    }

    fn runs(&self, commands: &[&str]) -> AgentBlockV1 {
        let mut agent = self.reads();
        agent.permissions.run_commands = commands
            .iter()
            .map(|command| {
                let mut words = command.split(' ').map(str::to_owned);
                AllowedCommandV1 {
                    executable: words.next().unwrap_or_default(),
                    args: words.collect(),
                }
            })
            .collect();
        agent
    }
}

fn action(id: &str, action: ActionNodeKind) -> ActionNodeV1 {
    ActionNodeV1 {
        id: AgentId::try_from(id.to_owned()).expect("a demonstration id is valid"),
        action,
        base_branch: None,
        linked_issue: None,
        timeout_minutes: None,
    }
}

fn hands(from: &str, to: &str, artifact: &str) -> AgentLinkV1 {
    mk_link(from, to, LinkKind::Forward, Some(artifact))
}

fn pipeline(
    name: &str,
    entry: &str,
    agents: Vec<AgentBlockV1>,
    links: Vec<AgentLinkV1>,
    actions: Vec<ActionNodeV1>,
) -> PipelineFileV1 {
    let mut agents = agents;
    for agent in &mut agents {
        agent.agent.transport = StepTransport::Cli;
        agent.limits.max_duration_secs = Some(30 * 60);
        agent.limits.max_turns = Some(60);
    }
    build_simple_pipeline_file(
        name,
        agents,
        links,
        actions,
        vec![AgentId::try_from(entry.to_owned()).expect("a demonstration id is valid")],
        Vec::new(),
    )
}

fn implementation() -> PipelineFileV1 {
    pipeline(
        "Implementation",
        "intake",
        vec![
            who("intake", "Rio", "claude", "haiku 5.5", "Sorts the request.").reads(),
            who(
                "specifier",
                "Nuvem",
                "claude",
                "opus 5.5",
                "Writes the plan as JSON.",
            )
            .reads(),
            {
                let mut code = who(
                    "code",
                    "Ferro",
                    "claude",
                    "sonnet 5.5",
                    "Writes the code of the plan.\nKeep the public contracts and run the checks before you hand it over.",
                )
                .writes(&["crates/ikore-ui"], Some(3), &["specifier"]);
                code.permissions.run_commands = who("code", "Ferro", "claude", "", "")
                    .runs(&["cargo check", "cargo fmt"])
                    .permissions
                    .run_commands;
                code
            },
            who(
                "tests",
                "Lince",
                "codex",
                "codex",
                "Runs the tests of what changed.",
            )
            .runs(&["cargo test"]),
            who(
                "visual-tests",
                "Vidro",
                "claude",
                "sonnet 5.5",
                "Checks the screen with the visual driver.",
            )
            .runs(&["qa-visual"]),
            who(
                "reviewer",
                "Bruma",
                "claude",
                "opus 5.5",
                "Reviews the diff and calls you at the checkpoint.",
            )
            .reviews(),
            who(
                "visualizer",
                "Prisma",
                "claude",
                "haiku 5.5",
                "Presents the checkpoint; it only reads.",
            )
            .reads(),
        ],
        vec![
            hands("intake", "specifier", "request.json"),
            hands("specifier", "code", "plan.json"),
            hands("code", "tests", "patch-notes.md"),
            hands("code", "visual-tests", "patch-notes.md"),
            hands("tests", "reviewer", "tests.json"),
            hands("visual-tests", "reviewer", "captures.zip"),
            hands("reviewer", "visualizer", "opinion.json"),
            hands("reviewer", "commit", "approval"),
        ],
        vec![action("commit", ActionNodeKind::Commit)],
    )
}

/// The Implementation of the branch `feat/canvas-zoom`: one more agent.
pub(crate) fn implementation_of_branch() -> PipelineFileV1 {
    let mut file = implementation();
    file.agents.push(
        who(
            "zoom-tests",
            "Iris",
            "claude",
            "sonnet 5.5",
            "Checks the canvas zoom frame by frame.",
        )
        .runs(&["qa-visual"]),
    );
    file.links
        .push(hands("code", "zoom-tests", "patch-notes.md"));
    file.links
        .push(hands("zoom-tests", "reviewer", "frames.json"));
    file
}

fn create_feature() -> PipelineFileV1 {
    pipeline(
        "Create feature",
        "feature-agent",
        vec![
            who(
                "feature-agent",
                "Ambar",
                "claude",
                "opus 5.5",
                "Talks with you and writes the feature.",
            )
            .reads(),
            who(
                "visualizer",
                "Coral",
                "claude",
                "haiku 5.5",
                "Shows the draft.",
            )
            .reads(),
        ],
        vec![
            hands("feature-agent", "save-feature", "feature.md"),
            hands("feature-agent", "visualizer", "draft.md"),
        ],
        vec![action("save-feature", ActionNodeKind::Commit)],
    )
}

fn security_review() -> PipelineFileV1 {
    pipeline(
        "Security review",
        "security-reviewer",
        vec![
            who(
                "security-reviewer",
                "Agata",
                "claude",
                "opus 5.5",
                "Looks for security flaws in the diff.",
            )
            .reads(),
            who(
                "second-reviewer",
                "Turmalina",
                "codex",
                "codex",
                "Gives a second opinion, from another model.",
            )
            .reads(),
            who(
                "summary-writer",
                "Jaspe",
                "claude",
                "haiku 5.5",
                "Joins the notes in one opinion.",
            )
            .reads(),
        ],
        vec![
            hands("security-reviewer", "second-reviewer", "findings.json"),
            hands("second-reviewer", "summary-writer", "findings-2.json"),
        ],
        Vec::new(),
    )
}

fn self_improvement() -> PipelineFileV1 {
    let judge = |id: &'static str, name: &'static str, does: &'static str| {
        who(id, name, "claude", "sonnet 5.5", does).reads()
    };
    pipeline(
        "Self-improvement",
        "test-judge",
        vec![
            judge("test-judge", "Cedro", "Judges the tests of each sample."),
            judge(
                "comment-judge",
                "Garca",
                "Judges the comments and the messages.",
            ),
            judge("call-judge", "Opala", "Judges the calls and the rounds."),
            who(
                "analyst",
                "Lume",
                "claude",
                "sonnet 5.5",
                "Groups the patterns and proposes small changes.",
            )
            .writes(&["proposals"], Some(3), &[]),
            who(
                "reviewer",
                "Seixo",
                "claude",
                "sonnet 5.5",
                "Reviews the proposals in its own session.",
            )
            .reviews(),
        ],
        vec![
            hands("prepare", "test-judge", "sample"),
            hands("prepare", "comment-judge", "sample"),
            hands("prepare", "call-judge", "sample"),
            hands("test-judge", "consolidate", "notes.json"),
            hands("comment-judge", "consolidate", "notes.json"),
            hands("call-judge", "consolidate", "notes.json"),
            hands("consolidate", "analyst", "results"),
            hands("analyst", "reviewer", "proposals"),
            hands("reviewer", "apply", "approval"),
        ],
        vec![
            action("prepare", ActionNodeKind::WaitChecks),
            action("consolidate", ActionNodeKind::WaitChecks),
            action("apply", ActionNodeKind::Commit),
        ],
    )
}

fn commit() -> PipelineFileV1 {
    pipeline(
        "Commit",
        "message-writer",
        vec![
            who(
                "message-writer",
                "Onix",
                "claude",
                "haiku 5.5",
                "Writes the message from the diff.",
            )
            .reads(),
            who(
                "hook-fixer",
                "Hera",
                "claude",
                "sonnet 5.5",
                "Fixes a hook failure without skipping the hook.",
            )
            .writes(&["src"], None, &[]),
        ],
        vec![
            hands("message-writer", "git-commit", "message.txt"),
            hands("git-commit", "hook-fixer", "hook failure"),
        ],
        vec![action("git-commit", ActionNodeKind::Commit)],
    )
}

fn pull_request() -> PipelineFileV1 {
    pipeline(
        "PR",
        "summary-writer",
        vec![
            who(
                "summary-writer",
                "Vereda",
                "claude",
                "sonnet 5.5",
                "Writes the PR summary.",
            )
            .reads(),
        ],
        vec![
            hands("summary-writer", "open-pr", "summary.md"),
            hands("open-pr", "wait-checks", "PR opened"),
        ],
        vec![
            action("open-pr", ActionNodeKind::PullRequest),
            action("wait-checks", ActionNodeKind::WaitChecks),
        ],
    )
}

fn architecture() -> CanvasSceneV1 {
    let shape = |id: &str,
                 kind: CanvasElementKindV1,
                 rect: [f32; 4],
                 color: CanvasSemanticColor,
                 label: &str| {
        CanvasElementV1 {
            id: id.into(),
            stroke_color: color,
            label: label.into(),
            ..CanvasElementV1::new(kind, rect[0], rect[1], rect[2], rect[3])
        }
    };
    let arrow = |id: &str, from: [f32; 2], to: [f32; 2], label: &str| CanvasElementV1 {
        id: id.into(),
        label: label.into(),
        ..CanvasElementV1::new(
            CanvasElementKindV1::Arrow {
                points: [[0.0, 0.0], [to[0] - from[0], to[1] - from[1]]],
                bidirectional: false,
                start_binding: None,
                end_binding: None,
            },
            from[0],
            from[1],
            (to[0] - from[0]).abs(),
            (to[1] - from[1]).abs(),
        )
    };
    let round = CanvasElementKindV1::Rectangle { round: true };
    CanvasSceneV1 {
        elements: vec![
            CanvasElementV1 {
                stroke_style: CanvasStrokeStyle::Dashed,
                ..shape(
                    "group",
                    round.clone(),
                    [0.0, 0.0, 1080.0, 340.0],
                    CanvasSemanticColor::Blue,
                    "",
                )
            },
            shape(
                "group-name",
                CanvasElementKindV1::Text { font_size: 16.0 },
                [24.0, 20.0, 300.0, 28.0],
                CanvasSemanticColor::Blue,
                "Architecture · local and native",
            ),
            shape(
                "ui",
                round.clone(),
                [50.0, 130.0, 240.0, 130.0],
                CanvasSemanticColor::Blue,
                "Native UI\nGPUI",
            ),
            shape(
                "core",
                round,
                [440.0, 130.0, 240.0, 130.0],
                CanvasSemanticColor::Green,
                "Domain core\nRust",
            ),
            shape(
                "sqlite",
                CanvasElementKindV1::Ellipse,
                [820.0, 130.0, 220.0, 130.0],
                CanvasSemanticColor::Amber,
                "SQLite",
            ),
            arrow("calls", [290.0, 195.0], [440.0, 195.0], "typed calls"),
            arrow("save", [680.0, 195.0], [820.0, 195.0], "save"),
        ],
        background_mode: if crate::theme::mode() == crate::theme::ThemeMode::Light {
            ikore_core::companion_drawings::CanvasBackgroundMode::Light
        } else {
            ikore_core::companion_drawings::CanvasBackgroundMode::Dark
        },
        ..CanvasSceneV1::default()
    }
}

/// The architecture drawing as the drawing tools open it.
pub(crate) fn open_drawing() -> ikore_core::companion_drawings::CompanionDrawing {
    ikore_core::companion_drawings::CompanionDrawing {
        id: "architecture".into(),
        project_id: PROJECT.into(),
        title: "System architecture".into(),
        scene: architecture(),
        viewport: Default::default(),
        revision: 1,
        basename: "system-architecture".into(),
        created_at: ago(9 * DAY),
        updated_at: ago(DAY),
        sync_status: ikore_core::companion_drawings::DrawingSyncStatus::Synced,
    }
}

fn run_state(urgency: TileUrgency, label: &str, summary: &str) -> NodeRuntimeView {
    NodeRuntimeView {
        status_label: label.into(),
        urgency: Some(urgency),
        summary: summary.into(),
        ..Default::default()
    }
}

fn done(summary: &str) -> NodeRuntimeView {
    run_state(TileUrgency::Done, "done", summary)
}

fn tab(
    id: &str,
    number: u64,
    urgency: TileUrgency,
    elapsed: &str,
    trigger: &str,
) -> ExecutionTabItem {
    ExecutionTabItem {
        execution_id: id.into(),
        label: format!("#{number}"),
        title: None,
        urgency,
        status_text: super::run_panel::state_text(urgency).into(),
        elapsed: Some(elapsed.into()),
        trigger: Some(trigger.into()),
        files_held: Vec::new(),
        paused: false,
    }
}

struct Tile {
    id: &'static str,
    kind: GridTileKind,
    file: PipelineFileV1,
    badge: &'static str,
    runs: Vec<ExecutionTabItem>,
    nodes: Vec<(&'static str, NodeRuntimeView)>,
}

impl Tile {
    fn entry(self) -> PipelineTileEntry {
        PipelineTileEntry {
            id: self.id.into(),
            title: self.file.name.clone(),
            kind: self.kind,
            storage: DefinitionStorage::Repository,
            state: DefinitionState::Valid,
            content_sha256: format!("demonstration-{}", self.id),
            urgency: self
                .runs
                .first()
                .map_or(TileUrgency::Idle, |run| run.urgency),
            header_badge: self.badge.into(),
            changed_on_branch: false,
            is_default_copy: false,
            fixed: false,
            file: Some(self.file),
            problems: Vec::new(),
            node_runtime: self
                .nodes
                .into_iter()
                .map(|(id, state)| (id.to_owned(), state))
                .collect(),
            executions: self.runs,
            drawing: None,
        }
    }
}

pub(crate) fn tiles() -> Vec<PipelineTileEntry> {
    use TileUrgency::{Done, NeedsYou, Running};
    let mut tiles: Vec<PipelineTileEntry> = [
        Tile {
            id: "create-feature",
            kind: GridTileKind::DefaultPipeline,
            file: create_feature(),
            badge: "needs you · #17",
            runs: vec![tab(
                "exec-17",
                17,
                NeedsYou,
                "22m",
                "conversation with the Feature Agent",
            )],
            nodes: vec![(
                "feature-agent",
                run_state(
                    NeedsYou,
                    "question",
                    "Asks where the app keeps the preferences",
                ),
            )],
        },
        Tile {
            id: "implementation",
            kind: GridTileKind::DefaultPipeline,
            file: implementation(),
            badge: "running · #43",
            runs: vec![
                ExecutionTabItem {
                    files_held: vec![
                        "crates/ikore-ui/src/projects_sidebar.rs".into(),
                        "crates/ikore-ui/src/theme.rs".into(),
                    ],
                    ..tab(RUN, 43, Running, "18m", "started by the Implement button")
                },
                tab(
                    "exec-41",
                    41,
                    Done,
                    "1d ago",
                    "started by the Implement button",
                ),
            ],
            nodes: vec![
                ("intake", done("Sorted it: a sidebar fix and a test")),
                (
                    "specifier",
                    NodeRuntimeView {
                        demo_tokens: Some(310_000),
                        sky_searches: vec!["projects_sidebar".into()],
                        ..done("Wrote plan.json with 4 tasks")
                    },
                ),
                (
                    "code",
                    NodeRuntimeView {
                        loop_round: 2,
                        loop_max: 3,
                        demo_tokens: Some(310_000),
                        sky_searches: vec!["sort_rows".into(), "theme::needs".into()],
                        ..done("Wrote projects_sidebar.rs and theme.rs; next: tests")
                    },
                ),
                (
                    "tests",
                    run_state(Running, "running", "Runs the tests of what changed"),
                ),
                (
                    "visual-tests",
                    run_state(
                        Running,
                        "running",
                        "Checks the screen with the visual driver",
                    ),
                ),
            ],
        },
        Tile {
            id: "security-review",
            kind: GridTileKind::UserPipeline,
            file: security_review(),
            badge: "last run 1d ago",
            runs: vec![tab("exec-4", 4, Done, "1d ago", "asked by Implementation")],
            nodes: vec![
                ("security-reviewer", done("Found nothing in the diff")),
                ("second-reviewer", done("Agrees: no findings")),
                ("summary-writer", done("Sent the opinion back")),
            ],
        },
        Tile {
            id: "self-improvement",
            kind: GridTileKind::DefaultPipeline,
            file: self_improvement(),
            badge: "needs you · #3",
            runs: vec![tab(
                "exec-3",
                3,
                NeedsYou,
                "2h",
                "started by Analyze, in Learning",
            )],
            nodes: vec![
                ("prepare", done("Chose 12 samples")),
                ("test-judge", done("Judged 12 samples")),
                ("comment-judge", done("Judged 12 samples")),
                ("call-judge", done("Judged 12 samples")),
                ("consolidate", done("32 valid notes of 36")),
                (
                    "analyst",
                    NodeRuntimeView {
                        loop_round: 2,
                        loop_max: 3,
                        ..done("Proposed 2 changes to Lince's request")
                    },
                ),
                (
                    "reviewer",
                    run_state(
                        NeedsYou,
                        "checkpoint",
                        "Approved version 2; waits for your decision",
                    ),
                ),
            ],
        },
        Tile {
            id: "commit",
            kind: GridTileKind::DefaultPipeline,
            file: commit(),
            badge: "last run 1h ago",
            runs: vec![tab(
                "exec-57",
                57,
                Done,
                "1h ago",
                "started by Implementation",
            )],
            nodes: vec![
                ("message-writer", done("Wrote the message")),
                ("git-commit", done("Committed in your name")),
            ],
        },
        Tile {
            id: "pr",
            kind: GridTileKind::DefaultPipeline,
            file: pull_request(),
            badge: "last run 2d ago",
            runs: vec![tab(
                "exec-12",
                12,
                Done,
                "2d ago",
                "started by the PR button",
            )],
            nodes: vec![
                ("summary-writer", done("Wrote the summary")),
                ("open-pr", done("Opened the pull request")),
                ("wait-checks", done("Every check passed")),
            ],
        },
    ]
    .into_iter()
    .map(Tile::entry)
    .collect();
    tiles.push(PipelineTileEntry {
        id: "drawing:architecture".into(),
        title: "System architecture".into(),
        kind: GridTileKind::ArchitectureDrawing,
        storage: DefinitionStorage::Repository,
        state: DefinitionState::Valid,
        content_sha256: String::new(),
        urgency: TileUrgency::Idle,
        header_badge: "saved".into(),
        changed_on_branch: false,
        is_default_copy: false,
        fixed: false,
        file: None,
        problems: Vec::new(),
        node_runtime: HashMap::new(),
        executions: Vec::new(),
        drawing: Some(Arc::new(architecture())),
    });
    tiles
}

pub(crate) fn links() -> Vec<InterPipelineArrow> {
    let link = |from: &str, to: &str, label: &str, both: bool| InterPipelineArrow {
        from_pipeline_id: from.into(),
        to_pipeline_id: to.into(),
        label: label.into(),
        bidirectional: both,
    };
    vec![
        link("create-feature", "implementation", "feature created", false),
        link("implementation", "security-review", "diff ⇄ opinion", true),
        link("implementation", "commit", "files + message", false),
        link("commit", "pr", "commit done", false),
    ]
}

/// The arrangement of the prototype, with the room the English labels need between blocks.
pub(crate) fn layout() -> PipelinesLocalLayout {
    let mut layout = PipelinesLocalLayout::default();
    /// A block and where it is.
    type Place = (&'static str, [f32; 2]);
    let places: [(&str, &[Place]); 2] = [
        (
            "implementation",
            &[
                ("intake", [40.0, 190.0]),
                ("specifier", [370.0, 190.0]),
                ("code", [690.0, 190.0]),
                ("tests", [1050.0, 70.0]),
                ("visual-tests", [1050.0, 320.0]),
                ("reviewer", [1400.0, 190.0]),
                ("visualizer", [1400.0, 420.0]),
                ("commit", [1730.0, 200.0]),
                ("zoom-tests", [1050.0, 560.0]),
            ],
        ),
        (
            "commit",
            &[
                ("message-writer", [40.0, 110.0]),
                ("git-commit", [380.0, 120.0]),
                ("hook-fixer", [360.0, 330.0]),
            ],
        ),
    ];
    for (pipeline, blocks) in places {
        for (block, place) in blocks {
            layout.set_node_pos(pipeline, block, *place);
        }
    }
    layout
}

// ------------------------------------------------------------------ terminals

const TEST_OUTPUT: &[&str] = &[
    "$ cargo test -p ikore-ui sidebar",
    "running 214 tests",
    "test sidebar::sort_settles_after_3s ... ok",
    "test sidebar::needs_wins_rollup ... ok",
    "test quota::no_jump_on_hover ... ok",
    "test dock::enter_hits_safe ... ok",
];
const VISUAL_OUTPUT: &[&str] = &[
    "$ qa-visual --screen pipelines --themes both",
    "captured 1440x900 dark",
    "captured 1440x900 light",
    "comparing with the reference",
    "canvas::keeps_place ... ok",
];
const CODE_OUTPUT: &[&str] = &[
    "Read crates/ikore-ui/src/projects_sidebar.rs",
    "Edit projects_sidebar.rs (+24 -5)",
    "$ cargo check -p ikore-ui",
    "Finished dev in 41.2s",
    "Edit theme.rs (+7 -1)",
    "$ cargo fmt --all",
];

pub(crate) fn terminals() -> Vec<TerminalTileEntry> {
    struct Cli {
        run: &'static str,
        project: &'static str,
        label: &'static str,
        elapsed: &'static str,
        pipeline: &'static str,
        agent: (&'static str, &'static str, &'static str, &'static str),
        urgency: TileUrgency,
        usage: (f32, u64),
        lines: &'static [&'static str],
    }
    [
        Cli {
            run: "exec-store-12",
            project: "loja-api",
            label: "Implementation #12",
            elapsed: "1h",
            pipeline: "implementation",
            agent: ("reviewer", "Breu", "Reviewer", "sonnet 5.5"),
            urgency: TileUrgency::NeedsYou,
            usage: (15.0, 441),
            lines: &[
                "Reading tests.json and captures.zip",
                "Checking the diff against the plan",
                "! note: no test covers a very long name",
                "opinion.json ready; calling the developer",
            ],
        },
        Cli {
            run: RUN,
            project: "ikore",
            label: "Implementation #43",
            elapsed: "18m",
            pipeline: "implementation",
            agent: ("tests", "Lince", "Tests", "codex"),
            urgency: TileUrgency::Running,
            usage: (22.0, 333),
            lines: TEST_OUTPUT,
        },
        Cli {
            run: RUN,
            project: "ikore",
            label: "Implementation #43",
            elapsed: "18m",
            pipeline: "implementation",
            agent: ("visual-tests", "Vidro", "Visual tests", "sonnet 5.5"),
            urgency: TileUrgency::Running,
            usage: (19.0, 1011),
            lines: VISUAL_OUTPUT,
        },
        Cli {
            run: "exec-docs-9",
            project: "docs-site",
            label: "Sync docs #9",
            elapsed: "7m",
            pipeline: "sync-docs",
            agent: ("docs", "Orvalho", "Docs", "sonnet 5.5"),
            urgency: TileUrgency::Running,
            usage: (12.0, 512),
            lines: &[
                "Read 6 excerpts of ikore",
                "Edit docs/agents.md (+38 -12)",
                "Checking the links",
            ],
        },
    ]
    .into_iter()
    .map(|cli| {
        let (agent, name, role, model) = cli.agent;
        TerminalTileEntry {
            run_id: format!("run-{}-{agent}", cli.run.trim_start_matches("exec-")),
            execution_id: cli.run.into(),
            execution_label: cli.label.into(),
            project: cli.project.into(),
            elapsed: Some(cli.elapsed.into()),
            background: false,
            pipeline_id: cli.pipeline.into(),
            agent_id: agent.into(),
            agent_name: name.into(),
            role: role.into(),
            model: model.into(),
            urgency: cli.urgency,
            status_label: super::run_panel::state_text(cli.urgency).into(),
            lines: cli.lines.iter().map(|line| (*line).to_owned()).collect(),
            usage: Some((cli.usage.0, cli.usage.1 << 20)),
        }
    })
    .collect()
}

pub(crate) fn resources() -> DetailedResourceSnapshot {
    let megabytes = |count: u64| count << 20;
    let owner = |id: &str,
                 kind: OwnerKind,
                 label: &str,
                 place: Option<(&str, &str, &str)>,
                 cpu: f64,
                 memory: u64,
                 processes: u32| OwnerResourceUsage {
        owner_id: id.into(),
        kind,
        label: label.into(),
        project_id: place.map(|(project, _, _)| project.into()),
        execution_id: place.map(|(_, run, _)| run.into()),
        agent_id: place.map(|(_, _, agent)| agent.into()),
        background: false,
        active_processes: processes,
        cpu_percent: cpu,
        working_set_bytes: megabytes(memory),
        private_bytes: megabytes(memory * 4 / 5),
        processes: Vec::new(),
    };
    let run = |id: &str, label: &str, place: (&str, &str, &str), cpu, memory, processes| {
        owner(
            id,
            OwnerKind::Execution,
            label,
            Some(place),
            cpu,
            memory,
            processes,
        )
    };
    DetailedResourceSnapshot {
        light: LightResourceSnapshot {
            sampled_at_ms: Utc::now().timestamp_millis(),
            memory_metric: MemoryMetric::WorkingSet,
            memory_metric_header: "Working Set (per owner)".into(),
            system_memory: SystemMemory {
                total_bytes: megabytes(32 * 1024),
                available_bytes: megabytes(11_366),
            },
            ram_band: ResourceBand::Green,
            load_band: ResourceBand::Green,
            active_cli_units: 4,
            active_cpu_units: 3,
            global_cli_cap: 14,
            cpu_knee_warning: false,
            owners: vec![
                run(
                    "exec-43:tests",
                    "Lince · Tests · codex",
                    (PROJECT, RUN, "tests"),
                    24.0,
                    399,
                    3,
                ),
                run(
                    "exec-43:visual-tests",
                    "Vidro · Visual tests · sonnet 5.5",
                    (PROJECT, RUN, "visual-tests"),
                    21.0,
                    1077,
                    3,
                ),
                run(
                    "exec-store-12:reviewer",
                    "Breu · Reviewer · sonnet 5.5",
                    ("proj-store", "exec-store-12", "reviewer"),
                    15.0,
                    441,
                    3,
                ),
                run(
                    "exec-docs-9:docs",
                    "Orvalho · Docs · sonnet 5.5",
                    ("proj-docs", "exec-docs-9", "docs"),
                    12.0,
                    512,
                    2,
                ),
            ],
        },
        external_owners: vec![
            owner("owner:app", OwnerKind::App, "Ikore", None, 8.0, 416, 4),
            owner("owner:sky", OwnerKind::Sky, "Sky", None, 8.0, 128, 1),
            owner(
                "owner:ollama",
                OwnerKind::Ollama,
                "Ollama",
                None,
                1.0,
                640,
                1,
            ),
            owner(
                "owner:mcp",
                OwnerKind::McpBridge,
                "Search bridges",
                None,
                5.0,
                67,
                4,
            ),
        ],
    }
}

/// The agents of the shown run as the terminal dock knows them, with the end of their output.
fn agents_snapshot() -> AgentsDashboardSnapshot {
    /// Step, agent, model, state, minutes since it started and the end of its output.
    type Step = (
        &'static str,
        &'static str,
        &'static str,
        TerminalRunStatus,
        i64,
        &'static [&'static str],
    );
    let steps: [Step; 5] = [
        (
            "intake",
            "Rio",
            "haiku 5.5",
            TerminalRunStatus::Completed,
            16,
            &[
                "Sorted it: a sidebar fix and a test",
                "request.json delivered",
            ],
        ),
        (
            "specifier",
            "Nuvem",
            "opus 5.5",
            TerminalRunStatus::Completed,
            11,
            &["Read 6 files", "plan.json delivered with 4 tasks"],
        ),
        (
            "code",
            "Ferro",
            "sonnet 5.5",
            TerminalRunStatus::Completed,
            3,
            CODE_OUTPUT,
        ),
        (
            "tests",
            "Lince",
            "codex",
            TerminalRunStatus::Running,
            3,
            TEST_OUTPUT,
        ),
        (
            "visual-tests",
            "Vidro",
            "sonnet 5.5",
            TerminalRunStatus::Running,
            3,
            VISUAL_OUTPUT,
        ),
    ];
    let slots = steps
        .into_iter()
        .enumerate()
        .map(|(index, (step, name, model, status, minutes, lines))| {
            let slot_id =
                ikore_core::custom_pipelines::automation_slot_id(PROJECT, "implementation", step);
            let backend = if model == "codex" {
                CliBackend::Codex
            } else {
                CliBackend::Claude
            };
            let run_id = format!("run-43-{step}");
            let started = ago(minutes);
            let ended = (status == TerminalRunStatus::Completed).then(|| ago(minutes - 1));
            FreeFormTerminalSnapshot {
                slot: TerminalSlot {
                    id: slot_id.clone(),
                    project_id: PROJECT.into(),
                    kind: "automation".into(),
                    agent_role: None,
                    label: name.into(),
                    execution_mode: AgentExecutionMode::CliProcess,
                    backend,
                    model: Some(model.into()),
                    model_profile: None,
                    model_source: CliModelSelectionSource::Default,
                    thinking_level: ThinkingLevel::Default,
                    session_policy: SessionPolicy::FreshPerRun,
                    custom_executable: None,
                    custom_args: vec![],
                    custom_risk_ack: false,
                    position: u32::try_from(index).unwrap_or_default(),
                    archived: false,
                    version: 1,
                    created_at: started.clone(),
                    updated_at: started.clone(),
                },
                recent_events: lines
                    .iter()
                    .enumerate()
                    .map(|(line, text)| TerminalEvent {
                        id: format!("{run_id}-{line}"),
                        run_id: run_id.clone(),
                        sequence: line as u64 + 1,
                        kind: TerminalEventKind::Stdout,
                        stream: Some("stdout".into()),
                        content: (*text).to_owned(),
                        redaction_count: 0,
                        redaction_categories: vec![],
                        created_at: started.clone(),
                        detail: None,
                        observed_at: None,
                    })
                    .collect(),
                recent_runs: vec![TerminalRun {
                    id: run_id.clone(),
                    project_id: PROJECT.into(),
                    slot: SessionSlot::Automation {
                        id: slot_id.clone(),
                    },
                    slot_id,
                    agent_role: None,
                    origin: ExecutionOrigin::Pipeline,
                    execution_mode: AgentExecutionMode::CliProcess,
                    backend: Some(backend),
                    model: Some(model.into()),
                    requested_model_profile: None,
                    model_source: CliModelSelectionSource::Default,
                    observed_model: None,
                    native_session_id: None,
                    pulsation_id: Some(RUN.into()),
                    job_id: None,
                    agent_run_id: None,
                    llm_execution_id: None,
                    status,
                    exit_code: ended.as_ref().map(|_| 0),
                    error_code: None,
                    error_message: None,
                    created_at: started.clone(),
                    started_at: Some(started.clone()),
                    finished_at: ended.clone(),
                    updated_at: ended.unwrap_or(started),
                    deadline_at: None,
                    termination_reason: None,
                    output_bytes: 0,
                    event_count: lines.len() as u64,
                    workspace_snapshot_hash: None,
                    launch_identity_sha256: None,
                    detected_cli_version: None,
                    adapter_contract_version: 1,
                    parent_run_id: None,
                    continuation_reason: None,
                    session_fingerprint: None,
                    observation_trial_id: None,
                }],
            }
        })
        .collect();
    AgentsDashboardSnapshot {
        terminals: TerminalsSnapshot {
            project_id: PROJECT.into(),
            agents: vec![],
            free_form_slots: vec![],
            archived_free_form_slots: vec![],
            automation_slots: slots,
            discovery: vec![],
        },
        fallbacks: vec![],
        free_form_bindings: vec![],
        api_executions: Default::default(),
        quota_deltas: Default::default(),
        live_activity: Vec::new(),
        pipelines: Default::default(),
        verifiers: Default::default(),
    }
}

// ------------------------------------------------------------------ edit and approve

const CANDIDATE_PATH: &str = "crates/ikore-ui/src/projects_sidebar.rs";

/// The paused stage the demonstration can edit and approve (`F28-Q58`).
pub(crate) fn candidate() -> (EditableCandidate, Vec<StagedCandidateFile>) {
    let file = |path: &str, content: &str| StagedCandidateFile {
        relative_path: path.into(),
        content: content.into(),
        sha256: "demonstration".into(),
        author_kind: "agent".into(),
    };
    (
        EditableCandidate {
            checkpoint_id: "demonstration-checkpoint".into(),
            expected_state_version: 1,
            pulsation_id: RUN.into(),
            execution_id: "demonstration-execution".into(),
            stage: PulsationStage::Code,
            error_code: "loop_exhausted".into(),
            diagnostic: "Still failing after 2 automatic return rounds. Check sidebar_order failed: the list must wait 3 s before it moves.".into(),
            allow_retry: true,
        },
        vec![
            file(
                CANDIDATE_PATH,
                "/// How long the list waits before it moves a row.\npub(crate) const SORT_SETTLE: Duration = Duration::from_secs(1);\n\nfn sort_rows(rows: &mut Vec<Row>) {\n    rows.sort_by(|a, b| a.attention.cmp(&b.attention).then(b.since.cmp(&a.since)));\n}\n",
            ),
            file(
                "crates/ikore-ui/src/theme.rs",
                "pub fn needs() -> Rgba {\n    rgb(pick(0xff9f5a, 0xd9661a))\n}\n",
            ),
        ],
    )
}

impl AppModel {
    /// Shows the demonstration. `paused` puts the run at "Edit and approve".
    pub(crate) fn seed_pipelines_demo(&mut self, paused: bool, cx: &mut Context<Self>) {
        let state = &mut self.pipelines_v4;
        state.demo = true;
        state.layout = layout();
        state.tiles = tiles();
        state.inter_arrows = links();
        state.terminal_tiles = terminals();
        state.cli_active_units = 4;
        state.cli_cap = 14;
        state.cli_queued = 0;
        state.resource_snapshot = Some(resources());
        state.stage.reset();
        if paused {
            let (candidate, files) = candidate();
            state.editable_candidates = vec![candidate];
            state.demo_candidate = files;
            if let Some(tile) = state.tile_mut("implementation") {
                tile.urgency = TileUrgency::NeedsYou;
                tile.header_badge = "needs you · #43".into();
                tile.executions[0].urgency = TileUrgency::NeedsYou;
                tile.executions[0].status_text = "needs you".into();
                tile.node_runtime
                    .retain(|id, _| id != "tests" && id != "visual-tests");
                tile.node_runtime.insert(
                    "code".into(),
                    NodeRuntimeView {
                        loop_round: 3,
                        loop_max: 3,
                        ..run_state(
                            TileUrgency::NeedsYou,
                            "needs you",
                            "Its version still fails the check sidebar_order",
                        )
                    },
                );
            }
        }
        self.quota.overview = Some(quota());
        let state = &mut self.pipelines_v4;
        if state.skills_chest.skills.is_empty() {
            for (name, body) in [
                (
                    "Small diff checklist",
                    "1. Read the contracts you touch.\n2. Change nothing the request does not ask for.\n3. Name the exact lines when you reject.",
                ),
                (
                    "Reproduce first",
                    "Write a test that shows the failure before you change the code.",
                ),
            ] {
                let _ = state.skills_chest.save_skill(name.into(), body.into());
            }
        }
        let mut snapshot = agents_snapshot();
        if paused {
            // The run stopped at the code: no test agent works and the sidebar asks for it.
            snapshot.terminals.automation_slots.truncate(3);
            for session in self
                .projects_sidebar
                .projects
                .iter_mut()
                .flat_map(|entry| &mut entry.sessions)
                .filter(|session| session.id == RUN)
            {
                session.status = SessionStatus::NeedsYou;
                session.state = session.status.state();
                if let Some(run) = &mut session.run {
                    run.agents = vec![SessionAgent {
                        id: "code".into(),
                        name: Some("Ferro".into()),
                        model: Some("sonnet 5.5".into()),
                    }];
                }
            }
        }
        let runs: Vec<TerminalRun> = snapshot
            .terminals
            .automation_slots
            .iter()
            .flat_map(|slot| slot.recent_runs.clone())
            .collect();
        self.agents.update(cx, |agents, _| {
            let generation = agents.begin(true);
            agents.apply_snapshot(generation, snapshot);
        });
        self.show_demo_runs_in_dock(&runs, cx);
        cx.notify();
    }
}

/// One account that used up its window and comes back with the run that waits for it.
fn quota() -> ikore_core::quota::QuotaOverview {
    use ikore_core::quota::{
        BackendQuota, QuotaOverview, QuotaSnapshot, QuotaSource, QuotaState, QuotaWindow,
    };
    let now = Utc::now();
    let window = QuotaWindow {
        scope: None,
        used_percent: 100.0,
        window_minutes: Some(300),
        resets_at: Some(now + Duration::minutes(42)),
    };
    QuotaOverview {
        backends: vec![BackendQuota {
            backend: CliBackend::Claude,
            state: QuotaState::Exhausted,
            snapshot: Some(QuotaSnapshot {
                backend: CliBackend::Claude,
                plan: None,
                windows: vec![window],
                source: QuotaSource::ClaudeStreamEvent,
                observed_at: now,
            }),
            projections: vec![None],
            sources: Vec::new(),
            disclosure: None,
            model_limits: Vec::new(),
            endpoint_switch: None,
        }],
        checked_at: now,
        credential_collectors_off: None,
    }
}

/// Agents that only exist on the inspected branch, by pipeline: the demonstration of `N49`.
pub(crate) fn branch_files(branch: &str) -> BTreeMap<String, PipelineFileV1> {
    if branch == "feat/canvas-zoom" {
        BTreeMap::from([("implementation".to_owned(), implementation_of_branch())])
    } else {
        BTreeMap::new()
    }
}
