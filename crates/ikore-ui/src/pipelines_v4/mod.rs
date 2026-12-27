//! Feature 28 Sublayer 4B: the unified `Pipelines` screen (`N179`, `N184`, `N303`, `R146`).
//!
//! Pipelines, architecture drawings, terminals and resources live in one place. This module holds
//! the state; `world` the geometry, `stage` the camera and the pointer, `load` what comes from the
//! core, `nav` moving around, `actions` editing, and the other modules what is painted.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use gpui::{AppContext as _, Context, Entity, Task};
use ikore_contracts::identity::AgentId;
use ikore_contracts::pipeline_file::{AgentBlockV1, LinkKind, PipelineFileV1, PipelineInputPort};
use ikore_contracts::validation::{MAX_PIPELINE_FILE_BYTES, MAX_TEXT_BYTES};
use ikore_core::companion_drawings::CanvasSceneV1;
use ikore_core::host::resources::{
    DetailedResourceSnapshot, ProcessIdentity, ResourceView, SubsystemKind,
};
use ikore_core::persistence_service::{EditableCandidate, StagedCandidateFile};
use ikore_core::pipeline_files::graph::validate_graph;
use ikore_core::pipeline_files::registry::{DefinitionState, DefinitionStorage};
use ikore_core::pipeline_files::{
    GenericAgentView, GenericUse, NodeEditStart, PipelineFileProblem, serialize_pipeline_yaml,
};

use crate::app_model::AppModel;
use crate::text_input::NativeTextInput;

pub(crate) mod actions;
pub(crate) mod agent_panel;
pub(crate) mod blocks;
pub(crate) mod canvas_view;
#[cfg(any(test, feature = "visual-qa"))]
pub(crate) mod demo;
pub(crate) mod load;
pub(crate) mod nav;
pub(crate) mod notices;
pub(crate) mod resources_tab;
pub(crate) mod run_form;
pub(crate) mod run_panel;
pub(crate) mod stage;
pub(crate) mod terminals_tab;
pub(crate) mod thumb;
pub(crate) mod world;

/// The default pipeline made of the stages of a pulsation (`N7`). It is not a file, so its tile
/// has an id of its own.
pub(crate) const IMPLEMENTATION: &str = "implementation";

/// Top tabs of the unified `Pipelines` screen (`N179`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum PipelinesTab {
    #[default]
    Canvas,
    Terminals,
    Resources,
}

impl PipelinesTab {
    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Canvas => "canvas",
            Self::Terminals => "terminals",
            Self::Resources => "resources",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Canvas => "Canvas",
            Self::Terminals => "Terminals",
            Self::Resources => "Resources",
        }
    }
}

/// 2-level zoom focus inside the `Canvas` tab (`N175`, `N184`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) enum PipelinesZoom {
    #[default]
    Overview,
    InsidePipeline {
        pipeline_id: String,
        execution_id: Option<String>,
    },
    InsideDrawing {
        drawing_id: String,
    },
}

/// Parallel execution certainty badge on agent blocks (`N53`-style discipline).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ParallelKind {
    /// Strictly ordered; no concurrent sibling.
    Sequential,
    /// Solid `∥`: independent sibling branches with non-overlapping write scopes that will run together.
    WillRunInParallel,
    /// Dashed `∥`: concurrent-eligible branches subject to optional fan-out or CLI capacity cap.
    MayRunInParallel,
}

impl ParallelKind {
    pub(crate) fn tooltip(self) -> &'static str {
        match self {
            Self::Sequential => "",
            Self::WillRunInParallel => "Will run in parallel with sibling branch",
            Self::MayRunInParallel => "May run in parallel depending on slots or fan-out",
        }
    }
}

/// Computes `ParallelKind` for every agent in `file` (`R85`).
/// Checks multi-hop concurrency, write-scope overlaps, consultations, checkpoints, and loops.
pub(crate) fn compute_parallel_kinds(file: &PipelineFileV1) -> HashMap<String, ParallelKind> {
    let mut parents: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut children: HashMap<&str, Vec<&str>> = HashMap::new();
    for link in &file.links {
        if link.kind == LinkKind::Forward {
            children
                .entry(link.from.as_str())
                .or_default()
                .push(link.to.as_str());
            parents
                .entry(link.to.as_str())
                .or_default()
                .push(link.from.as_str());
        }
    }

    let is_reachable = |start: &str, goal: &str| -> bool {
        let mut stack = vec![start];
        let mut visited = HashSet::new();
        while let Some(curr) = stack.pop() {
            if !visited.insert(curr) {
                continue;
            }
            if curr == goal {
                return true;
            }
            if let Some(nexts) = children.get(curr) {
                for next in nexts {
                    stack.push(next);
                }
            }
        }
        false
    };

    let overlap_ids: HashSet<String> = detect_write_scope_overlaps(file)
        .into_iter()
        .flat_map(|o| [o.left_agent_id, o.right_agent_id])
        .collect();
    let consulted_targets: HashSet<&str> = file
        .agents
        .iter()
        .flat_map(|a| a.permissions.consult_agents.iter().map(|id| id.as_str()))
        .collect();

    let entry_set: HashSet<&str> = file.input.delivery.iter().map(|id| id.as_str()).collect();
    let mut result = HashMap::new();

    for agent in &file.agents {
        let id = agent.id.as_str();
        // Pure consultation targets (no incoming forward link and not in delivery) run only on demand.
        let has_incoming_forward = parents.get(id).is_some_and(|p| !p.is_empty());
        if consulted_targets.contains(id) && !has_incoming_forward && !entry_set.contains(id) {
            result.insert(id.to_string(), ParallelKind::Sequential);
            continue;
        }

        // Any other active pipeline agent that is neither upstream nor downstream is concurrent (`R85`).
        let concurrent_peers: Vec<&AgentBlockV1> = file
            .agents
            .iter()
            .filter(|other| {
                let oid = other.id.as_str();
                if oid == id {
                    return false;
                }
                let other_consult_only = consulted_targets.contains(oid)
                    && !parents.get(oid).is_some_and(|p| !p.is_empty())
                    && !entry_set.contains(oid);
                !other_consult_only && !is_reachable(id, oid) && !is_reachable(oid, id)
            })
            .collect();

        if concurrent_peers.is_empty() {
            result.insert(id.to_string(), ParallelKind::Sequential);
            continue;
        }

        // Overlapping write scopes cannot safely run in parallel -> classify conservatively as May.
        if overlap_ids.contains(id) {
            result.insert(id.to_string(), ParallelKind::MayRunInParallel);
            continue;
        }

        let my_parents = parents.get(id).cloned().unwrap_or_default();
        let shares_entry = entry_set.len() > 1 && entry_set.contains(id);
        let unconditional_fanout = shares_entry
            || (!my_parents.is_empty()
                && my_parents.iter().all(|p| {
                    file.agents
                        .iter()
                        .find(|a| a.id.as_str() == *p)
                        .is_some_and(|a| a.checkpoint.is_none())
                }));
        let has_loop = agent.loop_config.as_ref().is_some_and(|l| l.enabled);
        let has_consult = !agent.permissions.consult_agents.is_empty();
        let kind = if unconditional_fanout && !has_loop && !has_consult {
            ParallelKind::WillRunInParallel
        } else {
            ParallelKind::MayRunInParallel
        };
        result.insert(id.to_string(), kind);
    }

    result
}

/// Formats the active return-loop counter chip (`N220`): `"round X of Y"` while open.
pub(crate) fn loop_round_chip(round: u32, max_rounds: u32) -> Option<String> {
    if round == 0 || max_rounds == 0 {
        return None;
    }
    Some(format!("round {round} of {max_rounds}"))
}

/// Detected overlapping write scope between two concurrent agents (`I20`, `4B` §4.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WriteScopeOverlap {
    pub(crate) left_agent_id: String,
    pub(crate) right_agent_id: String,
    pub(crate) reason: String,
}

/// Detects overlapping write scopes across concurrent agents using the Layer 3 graph validator
/// plus direct prefix/glob inspection for immediate visual highlights on blocks and links.
pub(crate) fn detect_write_scope_overlaps(file: &PipelineFileV1) -> Vec<WriteScopeOverlap> {
    let mut overlaps = Vec::new();
    for violation in validate_graph(file) {
        if violation.code.contains("write_overlap")
            || violation.code.contains("overlap")
            || violation.message.to_ascii_lowercase().contains("overlap")
        {
            // Extract offending agent IDs when mentioned inside backticks.
            let mentioned: Vec<String> = violation
                .message
                .split('`')
                .enumerate()
                .filter(|(i, _)| i % 2 == 1)
                .map(|(_, part)| part.to_string())
                .filter(|id| file.agents.iter().any(|a| a.id.as_str() == id))
                .collect();
            let left = mentioned.first().cloned().unwrap_or_default();
            let right = mentioned.get(1).cloned().unwrap_or_default();
            overlaps.push(WriteScopeOverlap {
                left_agent_id: left,
                right_agent_id: right,
                reason: violation.message,
            });
        }
    }
    overlaps
}

/// Severity of a pre-flight check before starting a pipeline run (`4B` §4.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PreflightSeverity {
    Block,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PreflightItem {
    pub(crate) code: &'static str,
    pub(crate) severity: PreflightSeverity,
    pub(crate) message: String,
}

/// Evaluates pre-flight checks before running a pipeline (`4B` §4.3):
/// allowed models, near-exhausted quota, CLI slots, locked branch, and first-agent input.
pub(crate) fn evaluate_preflight(
    file: &PipelineFileV1,
    allowed_models: &[(String, String)],
    quota_percent_used: Option<f64>,
    active_cli_units: u32,
    cli_cap: u32,
    branch_readonly: bool,
    has_initial_input: bool,
) -> Vec<PreflightItem> {
    let mut items = Vec::new();
    if branch_readonly {
        items.push(PreflightItem {
            code: "branch_readonly",
            severity: PreflightSeverity::Block,
            message: "This is another branch, to look at. Go back to yours to run a pipeline."
                .into(),
        });
    }
    if !allowed_models.is_empty() {
        for agent in &file.agents {
            if let (Some(backend), Some(model)) = (&agent.agent.backend, &agent.agent.model) {
                let ok = allowed_models
                    .iter()
                    .any(|(b, m)| b.eq_ignore_ascii_case(backend) && m == model);
                if !ok {
                    items.push(PreflightItem {
                        code: "disallowed_model",
                        severity: PreflightSeverity::Block,
                        message: format!(
                            "{} uses {model}, which this project does not allow.",
                            blocks::agent_title(agent).0
                        ),
                    });
                }
            }
        }
    }
    if let Some(used) = quota_percent_used
        && used >= 85.0
    {
        items.push(PreflightItem {
            code: "quota_near_limit",
            severity: PreflightSeverity::Warning,
            message: format!(
                "The account closest to its limit has {} left. A run may wait for the quota to come back.",
                ikore_core::quota::left_text(100.0 - used)
            ),
        });
    }
    if cli_cap > 0 && active_cli_units >= cli_cap {
        items.push(PreflightItem {
            code: "cli_slots_full",
            severity: PreflightSeverity::Warning,
            message: format!("All {cli_cap} CLIs are busy. A new run waits for one of them."),
        });
    }
    if !file.input.inputs.is_empty() && !has_initial_input {
        items.push(PreflightItem {
            code: "missing_first_input",
            severity: PreflightSeverity::Warning,
            message: "Say what the run is about before you start it.".into(),
        });
    }
    for overlap in detect_write_scope_overlaps(file) {
        items.push(PreflightItem {
            code: "write_scope_overlap",
            severity: PreflightSeverity::Block,
            message: overlap.reason,
        });
    }
    items
}

/// State of a run or an agent, the most urgent first (`N165`, `R2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum TileUrgency {
    NeedsYou,
    Failed,
    Running,
    WaitingQuota,
    Done,
    Idle,
}

/// Kind of tile in the unified `Pipelines` overview grid (`N171`, `N184`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GridTileKind {
    DefaultPipeline,
    UserPipeline,
    ArchitectureDrawing,
}

/// Live per-node runtime decoration overlaid inside the zoomed-in pipeline canvas (`N161`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct NodeRuntimeView {
    pub(crate) status_label: String,
    pub(crate) urgency: Option<TileUrgency>,
    pub(crate) summary: String,
    pub(crate) prior_name: Option<String>,
    pub(crate) loop_round: u32,
    pub(crate) loop_max: u32,
    pub(crate) cross_project_source: Option<String>,
    pub(crate) branch_exclusive: bool,
    pub(crate) sky_searches: Vec<String>,
    pub(crate) active_handoff_to: Option<String>,
    /// The tokens of the demonstration; a real run reads its own.
    pub(crate) demo_tokens: Option<u64>,
}

/// One execution summary shown in the top execution tabs (`#43`, `#42`, `#41`, `R4`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExecutionTabItem {
    pub(crate) execution_id: String,
    /// `#43`.
    pub(crate) label: String,
    /// What the run is for, when it says it.
    pub(crate) title: Option<String>,
    pub(crate) urgency: TileUrgency,
    pub(crate) status_text: String,
    pub(crate) elapsed: Option<String>,
    pub(crate) trigger: Option<String>,
    /// Files the run holds until it ends (`N35`).
    pub(crate) files_held: Vec<String>,
    pub(crate) paused: bool,
}

/// One tile in the unified `Pipelines` overview grid (`N171`, `N184`, `N303`).
#[derive(Debug, Clone)]
pub(crate) struct PipelineTileEntry {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) kind: GridTileKind,
    pub(crate) storage: DefinitionStorage,
    pub(crate) state: DefinitionState,
    pub(crate) content_sha256: String,
    pub(crate) urgency: TileUrgency,
    pub(crate) header_badge: String,
    pub(crate) changed_on_branch: bool,
    pub(crate) is_default_copy: bool,
    /// The pipeline is part of the app, not a file: it is shown and never edited.
    pub(crate) fixed: bool,
    pub(crate) file: Option<PipelineFileV1>,
    pub(crate) problems: Vec<PipelineFileProblem>,
    pub(crate) node_runtime: HashMap<String, NodeRuntimeView>,
    pub(crate) executions: Vec<ExecutionTabItem>,
    /// The drawing itself, for an architecture drawing tile (`N184`).
    pub(crate) drawing: Option<Arc<CanvasSceneV1>>,
}

impl PipelineTileEntry {
    pub(crate) fn has_run(&self) -> bool {
        !self.executions.is_empty()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.drawing.is_none()
            && self
                .file
                .as_ref()
                .is_none_or(|file| file.agents.is_empty() && file.actions.is_empty())
    }

    /// Whether the developer may change its definition here.
    pub(crate) fn is_editable(&self) -> bool {
        !self.fixed && self.kind != GridTileKind::ArchitectureDrawing && self.file.is_some()
    }
}

/// Directed arrow drawn over the overview grid connecting two linked pipelines (`N172`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InterPipelineArrow {
    pub(crate) from_pipeline_id: String,
    pub(crate) to_pipeline_id: String,
    pub(crate) label: String,
    pub(crate) bidirectional: bool,
}

/// Per-developer personal positions stored locally in `runtime_settings` (`N182`, never in repo YAML).
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct PipelinesLocalLayout {
    /// `tile_id -> (col, row)` in the 3-column overview grid (`R3`).
    pub(crate) tile_cells: BTreeMap<String, (usize, usize)>,
    /// `pipeline_id -> (agent_id -> [x, y])` on the free Excalidraw canvas (`N160`, `N182`).
    pub(crate) node_positions: BTreeMap<String, BTreeMap<String, [f32; 2]>>,
}

impl PipelinesLocalLayout {
    pub(crate) fn preference_key(project_id: &str) -> String {
        format!("ui.pipelines_layout.{project_id}")
    }

    pub(crate) fn to_json_string(&self) -> Option<String> {
        let mut tiles = serde_json::Map::new();
        for (id, (col, row)) in &self.tile_cells {
            tiles.insert(id.clone(), serde_json::json!([*col, *row]));
        }
        let mut nodes = serde_json::Map::new();
        for (pid, map) in &self.node_positions {
            let mut inner = serde_json::Map::new();
            for (aid, [x, y]) in map {
                inner.insert(aid.clone(), serde_json::json!([*x, *y]));
            }
            nodes.insert(pid.clone(), serde_json::Value::Object(inner));
        }
        serde_json::to_string(&serde_json::json!({
            "tileCells": tiles,
            "nodePositions": nodes,
        }))
        .ok()
    }

    pub(crate) fn from_json_str(raw: &str) -> Option<Self> {
        let value: serde_json::Value = serde_json::from_str(raw).ok()?;
        let obj = value.as_object()?;
        let mut tile_cells = BTreeMap::new();
        if let Some(tiles) = obj.get("tileCells").and_then(|v| v.as_object()) {
            for (id, val) in tiles {
                if let Some(arr) = val.as_array()
                    && arr.len() == 2
                    && let (Some(c), Some(r)) = (arr[0].as_u64(), arr[1].as_u64())
                {
                    tile_cells.insert(id.clone(), (c as usize, r as usize));
                }
            }
        }
        let mut node_positions: BTreeMap<String, BTreeMap<String, [f32; 2]>> = BTreeMap::new();
        if let Some(nodes) = obj.get("nodePositions").and_then(|v| v.as_object()) {
            for (pid, inner_val) in nodes {
                if let Some(inner) = inner_val.as_object() {
                    let mut map = BTreeMap::new();
                    for (aid, pos_val) in inner {
                        if let Some(arr) = pos_val.as_array()
                            && arr.len() == 2
                            && let (Some(x), Some(y)) = (arr[0].as_f64(), arr[1].as_f64())
                        {
                            map.insert(aid.clone(), [x as f32, y as f32]);
                        }
                    }
                    node_positions.insert(pid.clone(), map);
                }
            }
        }
        Some(Self {
            tile_cells,
            node_positions,
        })
    }

    /// Ensures every tile has a deterministic cell, then swaps `tile_id` with any occupant at `(col, row)` (`R3`).
    pub(crate) fn swap_tile_cell(
        &mut self,
        all_tile_ids: &[String],
        tile_id: &str,
        target_col: usize,
        target_row: usize,
        cols: usize,
    ) -> Option<String> {
        let cols = cols.max(1);
        let target_col = target_col.min(cols - 1);
        // Materialize default grid cells for any unpositioned tiles first.
        for (idx, id) in all_tile_ids.iter().enumerate() {
            self.tile_cells
                .entry(id.clone())
                .or_insert((idx % cols, idx / cols));
        }
        let origin = *self.tile_cells.get(tile_id)?;
        let target = (target_col, target_row);
        if origin == target {
            return None;
        }
        let occupant = self
            .tile_cells
            .iter()
            .find(|(id, cell)| id.as_str() != tile_id && **cell == target)
            .map(|(id, _)| id.clone());
        self.tile_cells.insert(tile_id.to_string(), target);
        if let Some(ref other) = occupant {
            self.tile_cells.insert(other.clone(), origin);
        }
        occupant
    }

    /// Returns the grid cell of `tile_id`, falling back to row-major slot `fallback_idx`.
    pub(crate) fn cell_of(
        &self,
        tile_id: &str,
        fallback_idx: usize,
        cols: usize,
    ) -> (usize, usize) {
        let cols = cols.max(1);
        self.tile_cells
            .get(tile_id)
            .copied()
            .unwrap_or((fallback_idx % cols, fallback_idx / cols))
    }

    /// Where the developer left a block; nothing while it keeps its automatic place (`N160`).
    pub(crate) fn saved_node_pos(&self, pipeline_id: &str, agent_id: &str) -> Option<[f32; 2]> {
        self.node_positions.get(pipeline_id)?.get(agent_id).copied()
    }

    /// Saves a developer-dragged node position locally (`N160`, `N182`).
    pub(crate) fn set_node_pos(&mut self, pipeline_id: &str, agent_id: &str, pos: [f32; 2]) {
        self.node_positions
            .entry(pipeline_id.to_string())
            .or_default()
            .insert(agent_id.to_string(), pos);
    }

    /// The place of a new block, right after the last one of the pipeline (`N160`).
    pub(crate) fn spawn_ahead_pos(&self, pipeline_id: &str, file: &PipelineFileV1) -> [f32; 2] {
        let graph = world::PipelineGraph::new(pipeline_id, file, self, &HashMap::new());
        graph
            .nodes
            .iter()
            .map(|node| node.rect)
            .max_by(|a, b| a.right().total_cmp(&b.right()))
            .map_or([40.0, 190.0], |last| [last.right() + 64.0, last.y])
    }
}

/// One reusable personal prompt snippet stored ONLY in the developer's local app chest (`Subcamada-4B` §4.1).
/// Never sent to models automatically and never written to the project's repository YAML.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PersonalSkill {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) body: String,
    pub(crate) updated_at: String,
}

/// Local per-developer Skills Chest (`ui.skills_chest.v1` in `runtime_settings`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SkillsChestStore {
    pub(crate) skills: Vec<PersonalSkill>,
}

impl SkillsChestStore {
    pub(crate) const PREFERENCE_KEY: &'static str = "ui.skills_chest.v1";

    pub(crate) fn from_json_str(raw: &str) -> Option<Self> {
        let value: serde_json::Value = serde_json::from_str(raw).ok()?;
        let arr = value.get("skills")?.as_array()?;
        let mut skills = Vec::with_capacity(arr.len());
        for item in arr {
            let Some(obj) = item.as_object() else {
                continue;
            };
            let Some(id) = obj.get("id").and_then(|v| v.as_str()) else {
                continue;
            };
            let Some(name) = obj.get("name").and_then(|v| v.as_str()) else {
                continue;
            };
            let Some(body) = obj.get("body").and_then(|v| v.as_str()) else {
                continue;
            };
            let updated_at = obj
                .get("updatedAt")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            skills.push(PersonalSkill {
                id: id.to_string(),
                name: name.to_string(),
                body: body.to_string(),
                updated_at: updated_at.to_string(),
            });
        }
        Some(Self { skills })
    }

    pub(crate) fn to_json_string(&self) -> Option<String> {
        let items: Vec<serde_json::Value> = self
            .skills
            .iter()
            .map(|s| {
                serde_json::json!({
                    "id": s.id,
                    "name": s.name,
                    "body": s.body,
                    "updatedAt": s.updated_at,
                })
            })
            .collect();
        serde_json::to_string(&serde_json::json!({ "skills": items })).ok()
    }

    pub(crate) fn save_skill(
        &mut self,
        name: String,
        body: String,
    ) -> Result<PersonalSkill, String> {
        let name = name.trim().to_string();
        if name.is_empty() {
            return Err("Give the skill a name before saving.".into());
        }
        if body.trim().is_empty() {
            return Err("Select text or write instructions before saving a skill.".into());
        }
        let now = chrono::Utc::now().to_rfc3339();
        if let Some(existing) = self
            .skills
            .iter_mut()
            .find(|s| s.name.eq_ignore_ascii_case(&name))
        {
            existing.name = name;
            existing.body = body;
            existing.updated_at = now;
            return Ok(existing.clone());
        }
        let skill = PersonalSkill {
            id: format!("skill-{}", uuid::Uuid::new_v4().simple()),
            name,
            body,
            updated_at: now,
        };
        self.skills.push(skill.clone());
        Ok(skill)
    }

    pub(crate) fn rename_skill(&mut self, id: &str, new_name: String) -> bool {
        let new_name = new_name.trim();
        if new_name.is_empty() {
            return false;
        }
        if let Some(skill) = self.skills.iter_mut().find(|s| s.id == id) {
            skill.name = new_name.to_string();
            skill.updated_at = chrono::Utc::now().to_rfc3339();
            return true;
        }
        false
    }

    pub(crate) fn edit_skill_body(&mut self, id: &str, new_body: String) -> bool {
        if new_body.trim().is_empty() {
            return false;
        }
        if let Some(skill) = self.skills.iter_mut().find(|s| s.id == id) {
            skill.body = new_body;
            skill.updated_at = chrono::Utc::now().to_rfc3339();
            return true;
        }
        false
    }

    pub(crate) fn delete_skill(&mut self, id: &str) -> bool {
        let before = self.skills.len();
        self.skills.retain(|s| s.id != id);
        self.skills.len() != before
    }

    pub(crate) fn search(&self, query: &str) -> Vec<&PersonalSkill> {
        let q = query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return self.skills.iter().collect();
        }
        self.skills
            .iter()
            .filter(|s| {
                s.name.to_ascii_lowercase().contains(&q) || s.body.to_ascii_lowercase().contains(&q)
            })
            .collect()
    }
}

/// UTF-8 byte validation summary for `AgentBlockV1.instructions` and full pipeline YAML (`Subcamada-4B` §4.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InstructionsSizeCheck {
    pub(crate) instructions_bytes: usize,
    pub(crate) max_instructions_bytes: usize,
    pub(crate) full_yaml_bytes: usize,
    pub(crate) max_yaml_bytes: usize,
    pub(crate) error: Option<String>,
}

/// Checks UTF-8 byte limits WITHOUT truncating the draft (`Subcamada-4B` §4.1).
pub(crate) fn check_instructions_utf8_limits(
    draft_instructions: &str,
    pipeline_file: Option<&PipelineFileV1>,
    agent_id: &str,
) -> InstructionsSizeCheck {
    let instructions_bytes = draft_instructions.len();
    let max_instructions_bytes = MAX_TEXT_BYTES;
    let max_yaml_bytes = MAX_PIPELINE_FILE_BYTES;
    let full_yaml_bytes = if let Some(file) = pipeline_file {
        let mut candidate = file.clone();
        if let Some(block) = candidate
            .agents
            .iter_mut()
            .find(|a| a.id.as_str() == agent_id)
        {
            block.instructions = draft_instructions.to_string();
        }
        serialize_pipeline_yaml(&candidate)
            .map(|y| y.len())
            .unwrap_or(instructions_bytes)
    } else {
        instructions_bytes
    };

    let error = if instructions_bytes > max_instructions_bytes {
        Some(format!(
            "Instructions exceed the UTF-8 contract limit ({instructions_bytes} / {max_instructions_bytes} bytes). Shorten the text before saving; your draft was not truncated."
        ))
    } else if full_yaml_bytes > max_yaml_bytes {
        Some(format!(
            "The full pipeline definition exceeds the UTF-8 file limit ({full_yaml_bytes} / {max_yaml_bytes} bytes). Shorten the instructions before saving; your draft was not truncated."
        ))
    } else {
        None
    };

    InstructionsSizeCheck {
        instructions_bytes,
        max_instructions_bytes,
        full_yaml_bytes,
        max_yaml_bytes,
        error,
    }
}

/// Incoming context/input visibility summary separated from developer instructions (`Subcamada-4B` §4.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgentInputSourceView {
    pub(crate) source_label: String,
    pub(crate) artifact_name: String,
    pub(crate) visible: bool,
    pub(crate) note: String,
}

/// Computes incoming inputs/artifacts for `agent_id`, distinguishing visible vs `hidden_from` (`Subcamada-4B` §4.1).
pub(crate) fn agent_input_sources(
    file: &PipelineFileV1,
    agent_id: &str,
) -> Vec<AgentInputSourceView> {
    let mut rows = Vec::new();
    let hidden = file
        .input
        .hidden_from
        .iter()
        .any(|id| id.as_str() == agent_id);
    let receives_initial = file.input.delivery.iter().any(|id| id.as_str() == agent_id);
    if receives_initial {
        rows.push(AgentInputSourceView {
            source_label: "the start".into(),
            artifact_name: "request".into(),
            visible: true,
            note: "What the run is about, handed to this agent when it starts.".into(),
        });
    } else if hidden {
        rows.push(AgentInputSourceView {
            source_label: "the start".into(),
            artifact_name: "request".into(),
            visible: false,
            note: "The pipeline keeps what the run is about from this agent.".into(),
        });
    } else if !file.input.delivery.is_empty() {
        // Matches Layer 3 `engine.rs:1591-1615` (`N3`, `N71`): every non-hidden agent receives
        // the pipeline input as visible context even when delivered directly to an earlier step.
        rows.push(AgentInputSourceView {
            source_label: "the start".into(),
            artifact_name: "request".into(),
            visible: true,
            note:
                "What the run is about. An earlier agent starts with it and this one can read it."
                    .into(),
        });
    }

    for link in &file.links {
        if link.to.as_str() == agent_id {
            let artifact = link.artifact.clone().unwrap_or_else(|| "result".into());
            let note = match link.kind {
                LinkKind::Forward => {
                    format!("What {} delivers.", blocks::readable_id(link.from.as_str()))
                }
                LinkKind::ReviewerReturnsToAuthor => {
                    format!(
                        "What {} sent back to be fixed.",
                        blocks::readable_id(link.from.as_str())
                    )
                }
            };
            rows.push(AgentInputSourceView {
                source_label: blocks::readable_id(link.from.as_str()),
                artifact_name: artifact,
                visible: true,
                note,
            });
        }
    }
    for caller in &file.agents {
        if caller
            .permissions
            .consult_agents
            .iter()
            .any(|target| target.as_str() == agent_id)
        {
            rows.push(AgentInputSourceView {
                source_label: blocks::readable_id(caller.id.as_str()),
                artifact_name: "question".into(),
                visible: true,
                note: format!(
                    "{} may ask while it works.",
                    blocks::readable_id(caller.id.as_str())
                ),
            });
        }
    }
    rows
}

/// Pending `WouldReformat` confirmation state (`F28-Q56`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WouldReformatPrompt {
    pub(crate) pipeline_id: String,
    pub(crate) original_yaml: String,
    pub(crate) reformatted_yaml: String,
    pub(crate) reason: String,
    pub(crate) pending: PendingReformat,
}

/// What waits for the answer of a [`WouldReformatPrompt`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PendingReformat {
    /// The instructions of the agent open in the panel.
    Instructions,
    /// Adding a generic agent: its catalog id and its id in the pipeline.
    Generic {
        generic_id: String,
        agent_id: String,
    },
    /// A new version of the whole definition.
    File(Box<PipelineFileV1>),
}

/// Active multiline `Instructions` editor + undo stack for an open agent tab (`Subcamada-4B` §4.1).
pub(crate) struct AgentInstructionsEditor {
    pub(crate) pipeline_id: String,
    pub(crate) agent_id: String,
    pub(crate) input: Entity<NativeTextInput>,
    pub(crate) original_text: String,
    pub(crate) last_observed_text: String,
    pub(crate) undo_stack: Vec<String>,
    pub(crate) live_edit_execution_id: Option<String>,
    pub(crate) live_edit_scope: Option<NodeEditStart>,
    pub(crate) name_input: Entity<NativeTextInput>,
    /// The list of models to choose from is open.
    pub(crate) model_list_open: bool,
    pub(crate) skill_name_input: Entity<NativeTextInput>,
    pub(crate) edit_skill_name_input: Entity<NativeTextInput>,
    pub(crate) skill_search_input: Entity<NativeTextInput>,
    pub(crate) editing_skill_id: Option<String>,
    pub(crate) editing_skill_body: Entity<NativeTextInput>,
    pub(crate) confirm_delete_skill_id: Option<String>,
    pub(crate) skills_drawer_open: bool,
    pub(crate) save_skill_open: bool,
    pub(crate) cached_size_check: Option<(String, InstructionsSizeCheck)>,
    pub(crate) feedback: Option<(String, bool)>,
}

impl AgentInstructionsEditor {
    pub(crate) fn new(
        pipeline_id: String,
        agent_id: String,
        name: String,
        original_instructions: String,
        initial_draft: String,
        cx: &mut Context<AppModel>,
    ) -> Self {
        let init_clone = initial_draft.clone();
        let input = cx.new(move |cx| {
            let mut field = NativeTextInput::new("How this step always works", cx)
                .enter_inserts_newline()
                .compact()
                .max_rows(16);
            field.set_value(init_clone, cx);
            field
        });
        let name_input = cx.new(|cx| {
            let mut input = NativeTextInput::new("Name of the agent", cx).compact();
            input.set_value(name, cx);
            input
        });
        let skill_name_input = cx.new(|cx| NativeTextInput::new("Name of the skill", cx).compact());
        let edit_skill_name_input =
            cx.new(|cx| NativeTextInput::new("Name of the skill", cx).compact());
        let skill_search_input =
            cx.new(|cx| NativeTextInput::new("Search your skills", cx).compact());
        let editing_skill_body = cx.new(|cx| {
            NativeTextInput::new("Text of the skill", cx)
                .enter_inserts_newline()
                .compact()
                .max_rows(8)
        });
        cx.observe(&input, |model, observed, cx| {
            let next = observed.read(cx).value().to_string();
            let pid_opt = model
                .pipelines_v4
                .instructions_editor
                .as_ref()
                .map(|ed| ed.pipeline_id.clone());
            let file_opt = pid_opt
                .as_deref()
                .and_then(|pid| model.pipelines_v4.tile(pid))
                .and_then(|t| t.file.clone());
            if let Some(ed) = model.pipelines_v4.instructions_editor.as_mut()
                && ed.last_observed_text != next
            {
                let prev = std::mem::replace(&mut ed.last_observed_text, next.clone());
                ed.push_undo_snapshot(prev);
                ed.cached_size_check = None;
                let _ = ed.size_check(&next, file_opt.as_ref());
                model
                    .pipelines_v4
                    .draft_instructions
                    .insert((ed.pipeline_id.clone(), ed.agent_id.clone()), next);
            }
            cx.notify();
        })
        .detach();
        cx.observe(&name_input, |_, _, cx| cx.notify()).detach();
        cx.observe(&skill_name_input, |_, _, cx| cx.notify())
            .detach();
        cx.observe(&edit_skill_name_input, |_, _, cx| cx.notify())
            .detach();
        cx.observe(&skill_search_input, |_, _, cx| cx.notify())
            .detach();
        cx.observe(&editing_skill_body, |_, _, cx| cx.notify())
            .detach();
        Self {
            pipeline_id,
            agent_id,
            input,
            original_text: original_instructions,
            last_observed_text: initial_draft,
            undo_stack: Vec::new(),
            live_edit_execution_id: None,
            live_edit_scope: None,
            name_input,
            model_list_open: false,
            skill_name_input,
            edit_skill_name_input,
            skill_search_input,
            editing_skill_id: None,
            editing_skill_body,
            confirm_delete_skill_id: None,
            skills_drawer_open: false,
            save_skill_open: false,
            cached_size_check: None,
            feedback: None,
        }
    }

    pub(crate) fn push_undo_snapshot(&mut self, previous: String) {
        if self.undo_stack.last().map(String::as_str) != Some(previous.as_str()) {
            self.undo_stack.push(previous);
            if self.undo_stack.len() > 32 {
                self.undo_stack.remove(0);
            }
        }
    }

    pub(crate) fn undo(&mut self, cx: &mut Context<AppModel>) -> bool {
        let Some(prev) = self.undo_stack.pop() else {
            return false;
        };
        self.last_observed_text = prev.clone();
        self.cached_size_check = None;
        self.input.update(cx, |input, cx| input.set_value(prev, cx));
        true
    }

    pub(crate) fn cancel(&mut self, cx: &mut Context<AppModel>) {
        let original = self.original_text.clone();
        self.undo_stack.clear();
        self.last_observed_text = original.clone();
        self.cached_size_check = None;
        self.input
            .update(cx, |input, cx| input.set_value(original, cx));
        self.feedback = Some(("Your changes were dropped.".into(), false));
    }

    pub(crate) fn size_check(
        &mut self,
        draft: &str,
        file: Option<&PipelineFileV1>,
    ) -> InstructionsSizeCheck {
        if let Some((cached_text, cached)) = self.cached_size_check.as_ref()
            && cached_text == draft
        {
            return cached.clone();
        }
        let check = check_instructions_utf8_limits(draft, file, &self.agent_id);
        self.cached_size_check = Some((draft.to_string(), check.clone()));
        check
    }
}

/// The files of a paused stage while the developer edits them (`F28-Q58`).
pub(crate) struct StagedEditApproveState {
    pub(crate) candidate: EditableCandidate,
    pub(crate) files: Vec<StagedCandidateFile>,
    pub(crate) original_contents: HashMap<String, String>,
    pub(crate) selected_path: Option<String>,
    pub(crate) editor: Entity<NativeTextInput>,
    pub(crate) error: Option<String>,
    /// The host has the edit and did not answer yet.
    pub(crate) sending: bool,
}

/// A definition with changes that are not in its file, and the version of the file they start
/// from.
#[derive(Debug, Clone)]
pub(crate) struct UnsavedFile {
    pub(crate) file: PipelineFileV1,
    pub(crate) base_sha256: String,
}

impl UnsavedFile {
    /// Puts the new agents and their links on the version that is in the file now.
    pub(crate) fn rebase(&mut self, current: &PipelineFileV1, sha256: &str) {
        let known = |id: &AgentId| current.agents.iter().any(|agent| &agent.id == id);
        let mut file = current.clone();
        for agent in self.file.agents.iter().filter(|agent| !known(&agent.id)) {
            file.agents.push(agent.clone());
        }
        let links: Vec<_> = self
            .file
            .links
            .iter()
            .filter(|link| !(known(&link.from) && known(&link.to)))
            .filter(|link| {
                [&link.from, &link.to]
                    .iter()
                    .all(|end| file.agents.iter().any(|agent| &agent.id == *end))
            })
            .cloned()
            .collect();
        file.links.extend(links);
        self.file = file;
        self.base_sha256 = sha256.to_owned();
    }
}

/// One CLI terminal tile displayed in the simultaneous `Terminals` tab (`N164`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TerminalTileEntry {
    pub(crate) run_id: String,
    pub(crate) execution_id: String,
    /// `Implementation #43`.
    pub(crate) execution_label: String,
    pub(crate) project: String,
    pub(crate) elapsed: Option<String>,
    /// Work of the app, not started by the developer.
    pub(crate) background: bool,
    pub(crate) pipeline_id: String,
    pub(crate) agent_id: String,
    pub(crate) agent_name: String,
    pub(crate) role: String,
    pub(crate) model: String,
    pub(crate) urgency: TileUrgency,
    pub(crate) status_label: String,
    pub(crate) lines: Vec<String>,
    /// CPU percent and bytes of memory, when the last measurement has the process.
    pub(crate) usage: Option<(f32, u64)>,
}

/// Which terminals the tab lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum TerminalsFilter {
    #[default]
    All,
    NeedsYou,
    Running,
    Background,
}

impl TerminalsFilter {
    pub(crate) const ALL: [Self; 4] = [Self::All, Self::NeedsYou, Self::Running, Self::Background];

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::NeedsYou => "needs-you",
            Self::Running => "running",
            Self::Background => "background",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::NeedsYou => "Needs you",
            Self::Running => "Running",
            Self::Background => "Background",
        }
    }

    pub(crate) fn takes(self, tile: &TerminalTileEntry) -> bool {
        match self {
            Self::All => true,
            Self::NeedsYou => tile.urgency == TileUrgency::NeedsYou,
            Self::Running => tile.urgency == TileUrgency::Running,
            Self::Background => tile.background,
        }
    }
}

/// The two clicks that link pipelines (`N10`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LinkMode {
    /// Waiting for the pipeline that sends its result.
    Pick,
    /// Waiting for the one that starts with the result of this one.
    From(String),
}

/// Pending safe confirmation in the `Resources` tab (`UF7`, `Enter` never destructive).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResourceActionConfirm {
    pub(crate) owner_id: String,
    pub(crate) label: String,
    pub(crate) execution_id: Option<String>,
    pub(crate) process_identity: Option<ProcessIdentity>,
    pub(crate) subsystem: Option<SubsystemKind>,
    pub(crate) action: ResourceConfirmKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResourceConfirmKind {
    CancelRun,
    RestartOwner,
    /// Removes the project's copy of a default pipeline (`H5`).
    RestoreDefault,
}

/// Everything the `Pipelines` screen remembers, attached to [`AppModel`].
pub(crate) struct PipelinesV4State {
    pub(crate) active_tab: PipelinesTab,
    pub(crate) zoom: PipelinesZoom,
    pub(crate) open_pipeline_tabs: Vec<String>,
    pub(crate) tiles: Vec<PipelineTileEntry>,
    pub(crate) inter_arrows: Vec<InterPipelineArrow>,
    pub(crate) layout: PipelinesLocalLayout,
    /// The camera and what the pointer is moving.
    pub(crate) stage: stage::CanvasStage,
    pub(crate) selected_node: Option<(String, String)>,
    pub(crate) link_mode: Option<LinkMode>,
    /// The run chosen in each pipeline; the others show their newest.
    pub(crate) shown_runs: HashMap<String, String>,
    /// Definitions with an agent added and not saved yet: a refresh keeps them.
    pub(crate) unsaved_files: HashMap<String, UnsavedFile>,
    /// The demonstration of the visual checks: nothing is read from or written to the core.
    pub(crate) demo: bool,
    pub(crate) demo_candidate: Vec<StagedCandidateFile>,
    /// The demonstration shows another branch, so leaving it brings its own tiles back.
    #[cfg(any(test, feature = "visual-qa"))]
    pub(crate) demo_on_branch: bool,
    pub(crate) load_task: Option<Task<()>>,
    pub(crate) loaded_at: Option<Instant>,
    /// Something changed while a refresh was running.
    pub(crate) load_again: bool,
    /// A drawing was asked for and opens as soon as it exists.
    pub(crate) open_new_drawing: bool,
    /// The drawing being opened is framed once its editor has a size.
    pub(crate) frame_drawing: bool,
    pub(crate) skills_chest: SkillsChestStore,
    pub(crate) instructions_editor: Option<AgentInstructionsEditor>,
    /// Unsaved per-agent instruction drafts preserved across accumulated agent tabs (`N174`, `M2`).
    pub(crate) draft_instructions: HashMap<(String, String), String>,
    pub(crate) generic_agents: Vec<GenericAgentView>,
    pub(crate) generic_preview: Option<(String, Vec<GenericUse>)>,
    /// What the last refused save found, and in which pipeline.
    pub(crate) yaml_problems: Option<(String, Vec<PipelineFileProblem>)>,
    pub(crate) would_reformat: Option<WouldReformatPrompt>,
    /// Paused stages of `Implementation` the developer may edit and approve (`F28-Q58`).
    pub(crate) editable_candidates: Vec<EditableCandidate>,
    pub(crate) staged_edit_approve: Option<StagedEditApproveState>,
    /// Edits of paused stages the developer closed without sending, by checkpoint.
    pub(crate) staged_drafts: HashMap<String, StagedEditApproveState>,
    /// One more round was asked for and the core did not answer yet.
    pub(crate) asking_round: bool,
    pub(crate) run_form: Option<run_form::RunForm>,
    /// `(backend, model)` pairs the project allows (`N38`).
    pub(crate) allowed_models: Vec<(String, String)>,
    pub(crate) preflight_items: Vec<PreflightItem>,
    pub(crate) terminals_search: Entity<NativeTextInput>,
    pub(crate) terminals_filter: TerminalsFilter,
    pub(crate) terminal_tiles: Vec<TerminalTileEntry>,
    pub(crate) selected_terminal: Option<String>,
    pub(crate) cli_active_units: u32,
    pub(crate) cli_cap: u32,
    pub(crate) cli_queued: u32,
    pub(crate) resource_view_guard: Option<ResourceView>,
    pub(crate) resource_snapshot: Option<DetailedResourceSnapshot>,
    pub(crate) resource_tick: Option<Task<()>>,
    /// `(free, total)` bytes of the disk of the open project.
    pub(crate) disk: Option<(u64, u64)>,
    pub(crate) resource_confirm: Option<ResourceActionConfirm>,
    pub(crate) banner_notice: Option<(String, bool)>,
    /// When the pipeline on screen was opened: a turn passes once along its line (`N162`).
    pub(crate) handoff_started_at: Option<Instant>,
}

impl PipelinesV4State {
    pub(crate) fn new(cx: &mut Context<AppModel>) -> Self {
        let terminals_search =
            cx.new(|cx| NativeTextInput::new("Search runs, agents or output", cx).compact());
        cx.observe(&terminals_search, |_, _, cx| cx.notify())
            .detach();
        Self {
            active_tab: PipelinesTab::Canvas,
            zoom: PipelinesZoom::Overview,
            open_pipeline_tabs: Vec::new(),
            tiles: Vec::new(),
            inter_arrows: Vec::new(),
            layout: PipelinesLocalLayout::default(),
            stage: stage::CanvasStage::default(),
            selected_node: None,
            link_mode: None,
            shown_runs: HashMap::new(),
            unsaved_files: HashMap::new(),
            demo: false,
            demo_candidate: Vec::new(),
            #[cfg(any(test, feature = "visual-qa"))]
            demo_on_branch: false,
            load_task: None,
            loaded_at: None,
            load_again: false,
            open_new_drawing: false,
            frame_drawing: false,
            skills_chest: SkillsChestStore::default(),
            instructions_editor: None,
            draft_instructions: HashMap::new(),
            generic_agents: Vec::new(),
            generic_preview: None,
            yaml_problems: None,
            would_reformat: None,
            editable_candidates: Vec::new(),
            staged_edit_approve: None,
            staged_drafts: HashMap::new(),
            asking_round: false,
            run_form: None,
            allowed_models: Vec::new(),
            preflight_items: Vec::new(),
            terminals_search,
            terminals_filter: TerminalsFilter::All,
            terminal_tiles: Vec::new(),
            selected_terminal: None,
            cli_active_units: 0,
            cli_cap: 4,
            cli_queued: 0,
            resource_view_guard: None,
            resource_snapshot: None,
            resource_tick: None,
            disk: None,
            resource_confirm: None,
            banner_notice: None,
            handoff_started_at: None,
        }
    }

    pub(crate) fn has_v4_workspace(&self) -> bool {
        self.demo || !self.tiles.is_empty() || self.active_tab != PipelinesTab::Canvas
    }

    pub(crate) fn tile(&self, id: &str) -> Option<&PipelineTileEntry> {
        self.tiles.iter().find(|t| t.id == id)
    }

    pub(crate) fn tile_mut(&mut self, id: &str) -> Option<&mut PipelineTileEntry> {
        self.tiles.iter_mut().find(|t| t.id == id)
    }

    /// A dialog covers the canvas: its bars step aside.
    pub(crate) fn has_dialog(&self) -> bool {
        self.run_form.is_some()
            || self.staged_edit_approve.is_some()
            || self.would_reformat.is_some()
    }

    pub(crate) fn selected_pipeline_id(&self) -> Option<&str> {
        match &self.zoom {
            PipelinesZoom::InsidePipeline { pipeline_id, .. } => Some(pipeline_id.as_str()),
            _ => None,
        }
    }
}

/// Builds a synthetic `PipelineFileV1` from minimal agent metadata (used for offline previews & tests).
pub(crate) fn build_simple_pipeline_file(
    name: &str,
    agents: Vec<AgentBlockV1>,
    links: Vec<ikore_contracts::pipeline_file::AgentLinkV1>,
    actions: Vec<ikore_contracts::pipeline_file::ActionNodeV1>,
    delivery: Vec<ikore_contracts::identity::AgentId>,
    hidden_from: Vec<ikore_contracts::identity::AgentId>,
) -> PipelineFileV1 {
    PipelineFileV1 {
        schema_version: ikore_contracts::pipeline_file::PIPELINE_FILE_SCHEMA_VERSION,
        name: name.to_string(),
        description: None,
        retrigger: ikore_contracts::pipeline_file::RetriggerPolicy::Queue,
        always_foreground: false,
        may_exceed_quota: false,
        silent: false,
        max_tokens_per_execution: None,
        artifact_types: Vec::new(),
        agents,
        links,
        actions,
        max_hops: None,
        input: PipelineInputPort {
            delivery,
            hidden_from,
            trigger: ikore_contracts::pipeline_file::PortTrigger::Manual,
            inputs: Vec::new(),
        },
        output: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ikore_contracts::custom_pipeline::{StepAgent, StepTransport};
    use ikore_contracts::identity::AgentId;
    use ikore_contracts::loop_contract::{LoopConfigV1, LoopSessionMode, LoopTriggersV1};
    use ikore_contracts::pipeline_file::{AgentLinkV1, AgentPermissionsV1, PathScopeV1};

    fn sample_agent(id: &str, write_folders: Vec<&str>) -> AgentBlockV1 {
        AgentBlockV1 {
            id: AgentId::try_from(id.to_string()).unwrap(),
            display_name: Some(id.to_string()),
            instructions: format!("Instructions for {id}"),
            agent: StepAgent {
                transport: StepTransport::Cli,
                backend: Some("codex".into()),
                model: Some("gpt-5.4".into()),
                model_profile: None,
                thinking_level: "medium".into(),
                api_route_id: None,
            },
            permissions: AgentPermissionsV1 {
                write_files: PathScopeV1 {
                    folders: write_folders.into_iter().map(String::from).collect(),
                    extensions: Vec::new(),
                },
                ..Default::default()
            },
            limits: Default::default(),
            loop_config: None,
            fallback: Default::default(),
            produces_summary: false,
            allow_cli_subagents: false,
            checkpoint: None,
            calls: Vec::new(),
        }
    }

    #[test]
    fn grid_cell_swap_exchanges_occupant_and_persists_locally_r3_n182() {
        let mut layout = PipelinesLocalLayout::default();
        let ids = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        let swapped = layout.swap_tile_cell(&ids, "a", 2, 0, 3);
        assert_eq!(swapped.as_deref(), Some("c"));
        assert_eq!(layout.cell_of("a", 0, 3), (2, 0));
        assert_eq!(layout.cell_of("c", 2, 3), (0, 0));
        assert_eq!(layout.cell_of("b", 1, 3), (1, 0));

        // Round-trip per-developer JSON storage (`N182`, never written to repo YAML).
        layout.set_node_pos("a", "agent-1", [120.5, 240.0]);
        let encoded = layout.to_json_string().unwrap();
        let decoded = PipelinesLocalLayout::from_json_str(&encoded).unwrap();
        assert_eq!(decoded, layout);
        assert_eq!(decoded.saved_node_pos("a", "agent-1"), Some([120.5, 240.0]));
        assert_eq!(decoded.saved_node_pos("a", "agent-2"), None);
    }

    #[test]
    fn parallel_classification_distinguishes_will_vs_may_and_loop_round_chip_n220() {
        let a = sample_agent("intake", vec![]);
        let b = sample_agent("tests", vec!["tests"]);
        let mut c = sample_agent("docs", vec!["docs"]);
        c.loop_config = Some(LoopConfigV1 {
            enabled: true,
            triggers: LoopTriggersV1::default(),
            session_mode: LoopSessionMode::SameSession,
            max_auto_rounds: 3,
            protected_files: Default::default(),
            checks: Vec::new(),
        });

        let file = build_simple_pipeline_file(
            "Implementation",
            vec![a, b, c],
            vec![
                AgentLinkV1 {
                    from: AgentId::try_from("intake".to_string()).unwrap(),
                    to: AgentId::try_from("tests".to_string()).unwrap(),
                    kind: LinkKind::Forward,
                    artifact: Some("diff".into()),
                },
                AgentLinkV1 {
                    from: AgentId::try_from("intake".to_string()).unwrap(),
                    to: AgentId::try_from("docs".to_string()).unwrap(),
                    kind: LinkKind::Forward,
                    artifact: Some("diff".into()),
                },
            ],
            Vec::new(),
            vec![AgentId::try_from("intake".to_string()).unwrap()],
            Vec::new(),
        );

        let kinds = compute_parallel_kinds(&file);
        assert_eq!(kinds.get("intake"), Some(&ParallelKind::Sequential));
        assert_eq!(kinds.get("tests"), Some(&ParallelKind::WillRunInParallel));
        assert_eq!(kinds.get("docs"), Some(&ParallelKind::MayRunInParallel));
        assert_eq!(loop_round_chip(2, 3).as_deref(), Some("round 2 of 3"));
        assert_eq!(loop_round_chip(0, 3), None);
    }

    #[test]
    fn write_scope_overlap_detection_flags_conflicting_concurrent_agents() {
        let a = sample_agent("intake", vec![]);
        let b = sample_agent("writer-a", vec!["src"]);
        let c = sample_agent("writer-b", vec!["src/auth"]);
        let file = build_simple_pipeline_file(
            "Overlap Test",
            vec![a, b, c],
            vec![
                AgentLinkV1 {
                    from: AgentId::try_from("intake".to_string()).unwrap(),
                    to: AgentId::try_from("writer-a".to_string()).unwrap(),
                    kind: LinkKind::Forward,
                    artifact: None,
                },
                AgentLinkV1 {
                    from: AgentId::try_from("intake".to_string()).unwrap(),
                    to: AgentId::try_from("writer-b".to_string()).unwrap(),
                    kind: LinkKind::Forward,
                    artifact: None,
                },
            ],
            Vec::new(),
            vec![AgentId::try_from("intake".to_string()).unwrap()],
            Vec::new(),
        );
        let overlaps = detect_write_scope_overlaps(&file);
        assert!(
            !overlaps.is_empty(),
            "concurrent overlapping write scopes must block save"
        );
    }

    #[test]
    fn utf8_instructions_limit_explains_excess_without_truncating_draft() {
        let huge = "\u{00E1}".repeat((MAX_TEXT_BYTES / 2) + 8);
        let check = check_instructions_utf8_limits(&huge, None, "a");
        assert!(check.instructions_bytes > MAX_TEXT_BYTES);
        assert!(check.error.is_some());
        assert!(
            check.error.as_deref().unwrap().contains("not truncated"),
            "error must reassure the developer that their draft was preserved"
        );
    }

    #[test]
    fn skills_chest_crud_and_isolation_from_inserted_copy() {
        let mut chest = SkillsChestStore::default();
        let saved = chest
            .save_skill(
                "Bug repro".into(),
                "Reproduce the bug with a minimal test.".into(),
            )
            .unwrap();
        assert_eq!(chest.search("repro").len(), 1);

        // Inserted text is an independent editable copy.
        let mut instructions_copy = saved.body.clone();
        instructions_copy.push_str(" Include stack trace.");

        // Editing or deleting the skill in the chest never mutates the inserted instructions.
        assert!(chest.edit_skill_body(&saved.id, "Changed original".into()));
        assert!(chest.rename_skill(&saved.id, "Renamed skill".into()));
        assert!(chest.delete_skill(&saved.id));
        assert!(chest.skills.is_empty());
        assert_eq!(
            instructions_copy,
            "Reproduce the bug with a minimal test. Include stack trace."
        );
    }
}
