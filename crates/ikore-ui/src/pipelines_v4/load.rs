//! Reads what the canvas shows from the core (`N7`, `N31`, `N184`): the definitions, their recent
//! runs, the default `Implementation` with its pulsations, the drawings and the links. It runs
//! off the interface thread; the screen only swaps the result in.

use std::collections::HashMap;
use std::sync::Arc;

use ikore_contracts::identity::AgentId;
use ikore_contracts::pipeline_file::{LinkKind, PipelineFileV1, PortTrigger};
use ikore_core::AppCore;
use ikore_core::orchestration::catalog::STAGES;
use ikore_core::persistence_service::{
    EditableCandidate, PersistenceService, PipelineRunSummary, Pulsation, PulsationStatus,
    SessionStatus,
};
use ikore_core::pipeline_files::GenericAgentView;
use ikore_core::pipeline_files::execution::NodeStatus;
use ikore_core::pipeline_files::registry::{DefinitionState, DefinitionStorage};

use super::actions::{builtin_id_for_copy, copy_id_for_builtin, mk_agent};
use super::{
    ExecutionTabItem, GridTileKind, IMPLEMENTATION, InterPipelineArrow, NodeRuntimeView,
    PipelineTileEntry, TileUrgency, build_simple_pipeline_file,
};
use crate::time::{clock_label, elapsed_since};

const RUNS_PER_PIPELINE: usize = 6;

/// What a refresh reads, before anything on screen changes.
pub(crate) struct LoadRequest {
    pub(crate) project_id: String,
    pub(crate) branch: Option<String>,
    /// The run each pipeline shows, by pipeline id.
    pub(crate) shown_runs: HashMap<String, String>,
    /// The model each stage of `Implementation` runs on, by stage.
    pub(crate) stage_models: HashMap<&'static str, (Option<String>, Option<String>)>,
}

#[derive(Default)]
pub(crate) struct PipelinesLoad {
    pub(crate) tiles: Vec<PipelineTileEntry>,
    pub(crate) arrows: Vec<InterPipelineArrow>,
    pub(crate) generic_agents: Vec<GenericAgentView>,
    pub(crate) editable_candidates: Vec<EditableCandidate>,
    pub(crate) allowed_models: Vec<(String, String)>,
}

pub(crate) fn urgency_of(status: SessionStatus) -> TileUrgency {
    match status {
        SessionStatus::NeedsYou => TileUrgency::NeedsYou,
        SessionStatus::Failed | SessionStatus::Unconfirmed => TileUrgency::Failed,
        SessionStatus::Running | SessionStatus::Queued => TileUrgency::Running,
        SessionStatus::WaitingQuota => TileUrgency::WaitingQuota,
        SessionStatus::Completed => TileUrgency::Done,
        SessionStatus::Cancelled | SessionStatus::Idle => TileUrgency::Idle,
    }
}

fn status_text(status: SessionStatus, paused: bool, until: Option<&str>) -> String {
    match status {
        SessionStatus::NeedsYou => "needs you",
        SessionStatus::Failed => "failed",
        _ if paused => "paused",
        SessionStatus::Running => "running",
        SessionStatus::WaitingQuota => {
            return match until.and_then(clock_label) {
                Some(time) => format!("back at {time}"),
                None => "waiting for quota".into(),
            };
        }
        SessionStatus::Unconfirmed => "not confirmed",
        SessionStatus::Queued => "waiting for a place",
        SessionStatus::Cancelled => "cancelled",
        SessionStatus::Completed => "done",
        SessionStatus::Idle => "idle",
    }
    .into()
}

fn time_of(status: SessionStatus, started: &str, finished: Option<&str>) -> Option<String> {
    match (status, finished) {
        (
            SessionStatus::Completed | SessionStatus::Cancelled | SessionStatus::Failed,
            Some(finished),
        ) => Some(match elapsed_since(finished)?.as_str() {
            "now" => "just now".into(),
            elapsed => format!("{elapsed} ago"),
        }),
        _ => elapsed_since(started),
    }
}

fn trigger_text(kind: &str) -> Option<String> {
    Some(
        match kind {
            "manual" => "started by you",
            "app_action" => "started by a button of the app",
            "default_event" | "domain_event" => "started by an event",
            "rerun" => "run again by you",
            _ => return None,
        }
        .into(),
    )
}

fn run_tab(run: &PipelineRunSummary) -> ExecutionTabItem {
    ExecutionTabItem {
        execution_id: run.id.clone(),
        label: format!("#{}", run.number),
        title: run
            .input
            .as_deref()
            .map(first_line)
            .filter(|line| !line.is_empty()),
        urgency: urgency_of(run.status),
        status_text: status_text(run.status, run.paused, run.waiting_until.as_deref()),
        elapsed: time_of(run.status, &run.started_at, run.finished_at.as_deref()),
        trigger: trigger_text(&run.trigger_kind),
        files_held: run.files_held.clone(),
        paused: run.paused,
    }
}

/// The header of a tile: its most urgent run, and how many more are going on (`R2`).
fn badge(runs: &[&PipelineRunSummary]) -> (TileUrgency, String) {
    let live = |run: &&&PipelineRunSummary| {
        !matches!(
            run.status,
            SessionStatus::Completed | SessionStatus::Cancelled | SessionStatus::Idle
        )
    };
    let count = runs.iter().filter(live).count();
    match runs.iter().filter(live).min_by_key(|run| run.status) {
        Some(run) => {
            let text = status_text(run.status, run.paused, run.waiting_until.as_deref());
            let more = if count > 1 {
                format!(" +{}", count - 1)
            } else {
                String::new()
            };
            (
                urgency_of(run.status),
                format!("{text} · #{}{more}", run.number),
            )
        }
        None => match runs.first() {
            Some(run) => (
                urgency_of(run.status),
                match time_of(run.status, &run.started_at, run.finished_at.as_deref()) {
                    Some(time) => format!("last run {time}"),
                    None => status_text(run.status, false, None),
                },
            ),
            None => (TileUrgency::Idle, "never ran".into()),
        },
    }
}

fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .chars()
        .take(120)
        .collect()
}

/// What each block says about the run on screen: its state, its rounds and the last line it said.
pub(crate) fn node_states(
    persistence: &PersistenceService,
    run_id: &str,
    file: Option<&PipelineFileV1>,
) -> HashMap<String, NodeRuntimeView> {
    let Ok(Some(view)) = persistence.pipeline_execution(run_id) else {
        return HashMap::new();
    };
    let checkpoints: HashMap<String, bool> = persistence
        .pending_pipeline_checkpoints(&view.project_id)
        .unwrap_or_default()
        .into_iter()
        .filter(|checkpoint| checkpoint.execution_id == run_id)
        .map(|checkpoint| (checkpoint.agent_id, checkpoint.question.is_some()))
        .collect();
    let rounds: HashMap<String, (u32, u32)> = persistence
        .pipeline_loops(run_id)
        .unwrap_or_default()
        .into_iter()
        .map(|round| (round.agent_id, (round.run_index, round.runs_max)))
        .collect();
    let mut states = HashMap::new();
    for node in &view.nodes {
        // Later runs of the same agent replace the earlier ones: the block shows the last.
        let (urgency, label) = match (checkpoints.get(&node.agent_id), node.status) {
            (Some(true), _) => (TileUrgency::NeedsYou, "question"),
            (Some(false), _) => (TileUrgency::NeedsYou, "checkpoint"),
            (None, NodeStatus::Running) => (TileUrgency::Running, "running"),
            (None, NodeStatus::Completed) => (TileUrgency::Done, "done"),
            (None, NodeStatus::Reused) => (TileUrgency::Done, "reused"),
            (None, NodeStatus::Failed) => (TileUrgency::Failed, "failed"),
            (None, NodeStatus::Interrupted) => (TileUrgency::Failed, "interrupted"),
            (None, NodeStatus::Cancelled) => (TileUrgency::Idle, "cancelled"),
            (None, NodeStatus::Waiting) => (TileUrgency::Idle, ""),
        };
        let summary = [
            &node.error,
            &node.warning,
            &node.progress,
            &node.output_text,
        ]
        .into_iter()
        .flatten()
        .map(|text| first_line(text))
        .find(|line| !line.is_empty())
        .unwrap_or_default();
        let (loop_round, loop_max) = rounds
            .get(&node.agent_id)
            .copied()
            .filter(|(run, _)| *run > 1)
            .unwrap_or_default();
        states.insert(
            node.agent_id.clone(),
            NodeRuntimeView {
                status_label: label.into(),
                urgency: Some(urgency),
                summary,
                loop_round,
                loop_max,
                ..Default::default()
            },
        );
    }
    // The turn that just passed runs once along its line (`N162`).
    for link in file.iter().flat_map(|file| &file.links) {
        let state = |id: &AgentId| states.get(id.as_str()).and_then(|state| state.urgency);
        if link.kind == LinkKind::Forward
            && state(&link.from) == Some(TileUrgency::Done)
            && state(&link.to) == Some(TileUrgency::Running)
            && let Some(from) = states.get_mut(link.from.as_str())
        {
            from.active_handoff_to = Some(link.to.as_str().to_owned());
        }
    }
    states
}

/// The default `Implementation` (`N7`): the six stages the host runs for a pulsation. It is not a
/// file, so it is drawn here from the stages themselves.
pub(crate) fn implementation_file(
    models: &HashMap<&'static str, (Option<String>, Option<String>)>,
) -> PipelineFileV1 {
    const DOES: [(&str, &str); 6] = [
        ("intake", "Sorts the request and the files it touches."),
        ("specification", "Writes what must be true when it is done."),
        ("contract", "Settles the interfaces before the code."),
        ("code", "Writes the code of the approved plan."),
        (
            "test",
            "Writes the tests that would fail without the change.",
        ),
        ("integrator", "Checks every criterion before the delivery."),
    ];
    const HANDS: [&str; 5] = [
        "classification",
        "specification",
        "contract",
        "code",
        "tests",
    ];
    let mut agents = Vec::new();
    for ((stage, db, _), (id, does)) in STAGES.iter().zip(DOES) {
        let (backend, model) = models.get(db).cloned().unwrap_or_default();
        let writes: &[&str] = match id {
            "code" => &["the files of the plan"],
            "test" => &["the test files of the plan"],
            _ => &[],
        };
        let rounds = matches!(id, "code" | "test").then_some(2);
        let mut agent = mk_agent(
            id,
            &super::blocks::readable_id(id),
            backend.as_deref().unwrap_or_default(),
            model.as_deref().unwrap_or_default(),
            does,
            writes,
            stage.requires_checkpoint(),
            rounds,
            &[],
        );
        agent.agent.backend = backend;
        agent.agent.model = model;
        agents.push(agent);
    }
    let links = HANDS
        .iter()
        .enumerate()
        .map(|(index, artifact)| {
            super::actions::mk_link(
                DOES[index].0,
                DOES[index + 1].0,
                LinkKind::Forward,
                Some(artifact),
            )
        })
        .collect();
    build_simple_pipeline_file(
        "Implementation",
        agents,
        links,
        Vec::new(),
        vec![AgentId::try_from("intake".to_owned()).expect("a stage id is a valid agent id")],
        Vec::new(),
    )
}

fn pulsation_status(pulsation: &Pulsation) -> SessionStatus {
    match pulsation.status {
        PulsationStatus::Checkpoint => SessionStatus::NeedsYou,
        PulsationStatus::Planning | PulsationStatus::Running => SessionStatus::Running,
        PulsationStatus::Failed if pulsation.terminal_reason.as_deref() == Some("user_cancel") => {
            SessionStatus::Cancelled
        }
        PulsationStatus::Failed => SessionStatus::Failed,
        PulsationStatus::Done => SessionStatus::Completed,
        PulsationStatus::Idle => SessionStatus::Queued,
    }
}

/// The stage states of one pulsation: behind it done, the current one as it is, ahead waiting.
pub(crate) fn stage_states(
    pulsation: &Pulsation,
    rounds: Option<(u32, u32)>,
) -> HashMap<String, NodeRuntimeView> {
    let current = STAGES
        .iter()
        .position(|(stage, _, _)| *stage == pulsation.stage)
        .unwrap_or_default();
    let status = pulsation_status(pulsation);
    let ids = [
        "intake",
        "specification",
        "contract",
        "code",
        "test",
        "integrator",
    ];
    ids.into_iter()
        .enumerate()
        .map(|(index, id)| {
            let (urgency, label) = if index < current || status == SessionStatus::Completed {
                (TileUrgency::Done, "done".to_owned())
            } else if index == current {
                let label = match status {
                    SessionStatus::NeedsYou => "checkpoint".to_owned(),
                    other => status_text(other, false, None),
                };
                (urgency_of(status), label)
            } else {
                (TileUrgency::Idle, String::new())
            };
            let (loop_round, loop_max) = rounds.filter(|_| index == current).unwrap_or_default();
            (
                id.to_owned(),
                NodeRuntimeView {
                    status_label: label,
                    urgency: Some(urgency),
                    loop_round,
                    loop_max,
                    ..Default::default()
                },
            )
        })
        .collect()
}

fn implementation_tile(
    persistence: &PersistenceService,
    request: &LoadRequest,
) -> PipelineTileEntry {
    let numbers = persistence
        .pulsation_numbers(&request.project_id)
        .unwrap_or_default();
    let mut pulsations = persistence
        .list_pulsations(ikore_core::persistence_service::ListPulsationsRequest {
            project_id: request.project_id.clone(),
        })
        .map(|response| response.pulsations)
        .unwrap_or_default();
    pulsations.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    let runs: Vec<PipelineRunSummary> = pulsations
        .iter()
        .take(RUNS_PER_PIPELINE)
        .map(|pulsation| {
            let status = pulsation_status(pulsation);
            let ended = matches!(
                status,
                SessionStatus::Completed | SessionStatus::Failed | SessionStatus::Cancelled
            );
            PipelineRunSummary {
                id: pulsation.id.clone(),
                number: numbers.get(&pulsation.id).copied().unwrap_or_default(),
                pipeline_id: IMPLEMENTATION.into(),
                status,
                paused: false,
                trigger_kind: "manual".into(),
                input: None,
                started_at: pulsation.created_at.clone(),
                finished_at: ended.then(|| pulsation.updated_at.clone()),
                waiting_until: None,
                files_held: persistence.files_held_by(&request.project_id, &pulsation.id),
            }
        })
        .collect();
    let (urgency, header_badge) = badge(&runs.iter().collect::<Vec<_>>());
    let shown = request
        .shown_runs
        .get(IMPLEMENTATION)
        .and_then(|id| pulsations.iter().find(|pulsation| &pulsation.id == id))
        .or(pulsations.first());
    PipelineTileEntry {
        id: IMPLEMENTATION.into(),
        title: "Implementation".into(),
        kind: GridTileKind::DefaultPipeline,
        storage: DefinitionStorage::App,
        state: DefinitionState::Valid,
        content_sha256: String::new(),
        urgency,
        header_badge,
        changed_on_branch: false,
        is_default_copy: false,
        fixed: true,
        file: Some(implementation_file(&request.stage_models)),
        problems: Vec::new(),
        node_runtime: shown
            .map(|pulsation| {
                let rounds = persistence
                    .pulsation_stage_rounds(&pulsation.id)
                    .unwrap_or_default();
                stage_states(pulsation, rounds)
            })
            .unwrap_or_default(),
        executions: runs
            .iter()
            .map(|run| ExecutionTabItem {
                title: pulsations
                    .iter()
                    .find(|pulsation| pulsation.id == run.id)
                    .map(|pulsation| pulsation.feature_name.clone())
                    .filter(|name| !name.trim().is_empty()),
                ..run_tab(run)
            })
            .collect(),
        drawing: None,
    }
}

/// Reads everything the canvas shows. A part that cannot be read leaves its place empty instead
/// of hiding the rest.
pub(crate) fn load(core: &AppCore, request: &LoadRequest) -> PipelinesLoad {
    let persistence = core.persistence();
    let project_id = request.project_id.as_str();
    let runs = persistence
        .recent_pipeline_runs(project_id, RUNS_PER_PIPELINE)
        .unwrap_or_default();
    let tile = |id: String,
                title: String,
                kind: GridTileKind,
                copy: bool,
                file: Option<PipelineFileV1>| {
        let own: Vec<&PipelineRunSummary> =
            runs.iter().filter(|run| run.pipeline_id == id).collect();
        let (urgency, header_badge) = badge(&own);
        let shown = request
            .shown_runs
            .get(&id)
            .cloned()
            .or_else(|| own.first().map(|run| run.id.clone()));
        let node_runtime = shown
            .map(|run| node_states(persistence, &run, file.as_ref()))
            .unwrap_or_default();
        PipelineTileEntry {
            title,
            kind,
            storage: DefinitionStorage::App,
            state: DefinitionState::Valid,
            content_sha256: String::new(),
            urgency,
            header_badge,
            changed_on_branch: false,
            is_default_copy: copy,
            fixed: false,
            file,
            problems: Vec::new(),
            node_runtime,
            executions: own.iter().map(|run| run_tab(run)).collect(),
            drawing: None,
            id,
        }
    };

    let mut tiles = vec![implementation_tile(persistence, request)];
    let mut copies = Vec::new();
    for definition in persistence
        .scan_pipeline_definitions(project_id)
        .unwrap_or_default()
    {
        let id = definition.pipeline_id;
        let copy = builtin_id_for_copy(&id).is_some();
        let title = definition
            .label
            .or(definition.name)
            .unwrap_or_else(|| id.clone());
        copies.push(id.clone());
        let mut entry = tile(
            id,
            title,
            if copy {
                GridTileKind::DefaultPipeline
            } else {
                GridTileKind::UserPipeline
            },
            copy,
            definition.file,
        );
        entry.storage = definition.storage;
        entry.state = definition.state;
        entry.content_sha256 = definition.content_sha256.unwrap_or_default();
        if !definition.problems.is_empty() {
            entry.urgency = TileUrgency::Failed;
            entry.header_badge = match definition.problems.len() {
                1 => "1 error in the file".into(),
                many => format!("{many} errors in the file"),
            };
        }
        entry.problems = definition.problems;
        tiles.push(entry);
    }
    for default in persistence
        .default_pipelines(project_id)
        .unwrap_or_default()
    {
        if copies.contains(&default.pipeline_id)
            || copies.contains(&copy_id_for_builtin(&default.pipeline_id))
        {
            continue;
        }
        let title = default.file.name.clone();
        let mut entry = tile(
            default.pipeline_id,
            title,
            GridTileKind::DefaultPipeline,
            false,
            Some(default.file),
        );
        if !default.enabled {
            entry.header_badge = "turned off".into();
        }
        tiles.push(entry);
    }
    if let Some(branch) = &request.branch {
        show_branch(persistence, project_id, branch, &mut tiles);
    }
    for drawing in core.drawings().list(project_id).unwrap_or_default() {
        tiles.push(PipelineTileEntry {
            id: format!("drawing:{}", drawing.id),
            title: drawing.title,
            kind: GridTileKind::ArchitectureDrawing,
            storage: DefinitionStorage::Repository,
            state: DefinitionState::Valid,
            content_sha256: String::new(),
            urgency: TileUrgency::Idle,
            header_badge: match elapsed_since(&drawing.updated_at).as_deref() {
                Some("now") => "saved just now".into(),
                Some(elapsed) => format!("saved {elapsed} ago"),
                None => "saved".into(),
            },
            changed_on_branch: false,
            is_default_copy: false,
            fixed: false,
            file: None,
            problems: Vec::new(),
            node_runtime: HashMap::new(),
            executions: Vec::new(),
            drawing: Some(Arc::new(drawing.scene)),
        });
    }

    PipelinesLoad {
        arrows: links_between(&tiles),
        tiles,
        generic_agents: persistence.generic_agents().unwrap_or_default(),
        editable_candidates: persistence
            .editable_candidates(project_id)
            .unwrap_or_default(),
        allowed_models: persistence
            .list_project_allowed_models(project_id)
            .unwrap_or_default()
            .into_iter()
            .map(|(backend, model)| (backend.as_str().to_owned(), model))
            .collect(),
    }
}

/// The pipelines of another branch, to look at (`N49`): their definitions without a run, with
/// the agents that only exist there marked.
fn show_branch(
    persistence: &PersistenceService,
    project_id: &str,
    branch: &str,
    tiles: &mut Vec<PipelineTileEntry>,
) {
    let Ok(definitions) = persistence.branch_pipeline_definitions(project_id, branch) else {
        return;
    };
    let mut there: HashMap<String, _> = definitions
        .into_iter()
        .map(|definition| (definition.pipeline_id.clone(), definition))
        .collect();
    tiles.retain_mut(|tile| {
        tile.executions.clear();
        tile.node_runtime.clear();
        if tile.storage != DefinitionStorage::Repository {
            tile.urgency = TileUrgency::Idle;
            tile.header_badge = "same as on your branch".into();
            return true;
        }
        let Some(definition) = there.remove(&tile.id) else {
            return false;
        };
        show_branch_file(tile, definition.file, definition.content_sha256);
        tile.problems = definition.problems;
        true
    });
    for (id, definition) in there {
        let title = definition
            .file
            .as_ref()
            .map_or_else(|| id.clone(), |file| file.name.clone());
        let mut tile = PipelineTileEntry {
            id,
            title,
            kind: GridTileKind::UserPipeline,
            storage: DefinitionStorage::Repository,
            state: DefinitionState::Valid,
            content_sha256: String::new(),
            urgency: TileUrgency::Idle,
            header_badge: String::new(),
            changed_on_branch: true,
            is_default_copy: false,
            fixed: false,
            file: None,
            problems: definition.problems,
            node_runtime: HashMap::new(),
            executions: Vec::new(),
            drawing: None,
        };
        show_branch_file(&mut tile, definition.file, definition.content_sha256);
        tiles.push(tile);
    }
}

/// Puts another branch's file in a tile and marks what your branch does not have.
pub(crate) fn show_branch_file(
    tile: &mut PipelineTileEntry,
    file: Option<PipelineFileV1>,
    sha256: Option<String>,
) {
    let known: Vec<String> = tile
        .file
        .iter()
        .flat_map(|file| &file.agents)
        .map(|agent| agent.id.as_str().to_owned())
        .collect();
    tile.changed_on_branch = tile.file != file;
    tile.urgency = TileUrgency::Idle;
    tile.header_badge = if tile.changed_on_branch {
        "this branch's version".into()
    } else {
        "same as on your branch".into()
    };
    for agent in file.iter().flat_map(|file| &file.agents) {
        if !known.iter().any(|id| id == agent.id.as_str()) {
            tile.node_runtime
                .entry(agent.id.as_str().to_owned())
                .or_default()
                .branch_exclusive = true;
        }
    }
    tile.file = file;
    if let Some(sha256) = sha256 {
        tile.content_sha256 = sha256;
    }
}

/// The links the definitions declare (`N10`): a pipeline another one starts, and one an agent
/// asks and waits for.
pub(crate) fn links_between(tiles: &[PipelineTileEntry]) -> Vec<InterPipelineArrow> {
    let mut links: Vec<InterPipelineArrow> = Vec::new();
    let mut add = |from: &str, to: &str, label: String, both: bool| {
        let known = links.iter_mut().find(|link| {
            (link.from_pipeline_id == from && link.to_pipeline_id == to)
                || (both && link.from_pipeline_id == to && link.to_pipeline_id == from)
        });
        match known {
            Some(link) => link.bidirectional |= both,
            None => links.push(InterPipelineArrow {
                from_pipeline_id: from.to_owned(),
                to_pipeline_id: to.to_owned(),
                label,
                bidirectional: both,
            }),
        }
    };
    let message = |id: &str| {
        tiles
            .iter()
            .find(|tile| tile.id == id)
            .and_then(|tile| tile.file.as_ref())
            .and_then(|file| file.output.as_ref())
            .map(|_| "result".to_owned())
            .unwrap_or_else(|| "when it ends".to_owned())
    };
    for tile in tiles {
        let Some(file) = &tile.file else {
            continue;
        };
        if let PortTrigger::Pipelines { sources, .. } = &file.input.trigger {
            for source in sources {
                add(source, &tile.id, message(source), false);
            }
        }
        for agent in &file.agents {
            for call in &agent.calls {
                add(&tile.id, &call.pipeline, "question ⇄ answer".into(), true);
            }
        }
    }
    links
}
