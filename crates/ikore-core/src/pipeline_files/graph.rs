//! Static analysis of one pipeline graph (`N15`, `N16`, `N44`, `N51` rule 1).
//!
//! `forward` links order the agents: an agent starts when every agent linked into it finished
//! (a join waits for all its branches). A `reviewer_returns_to_author` link is the return loop of
//! `3B`; it never orders anything and must point back to an agent upstream of the reviewer. Any
//! cycle made of `forward` links is refused.
//!
//! Two agents may run at the same time when neither is downstream of the other. Their write
//! scopes must then be disjoint, judged with the toolbox's own matching (`toolbox/bridge.rs`):
//! a folder covers itself and everything below it, `.` and `**` cover the whole repository, and
//! extensions compare without their leading dots. Windows compares names without case, so the
//! analysis does too, and a segment that may be an 8.3 short name is treated as overlapping
//! everything: when disjointness cannot be shown, parallel writing is refused.
//!
//! Commands that rewrite files (formatters, `Kind::Format`) only rewrite targets inside the write
//! scope, so they add nothing here. Other commands are governed at run time by file ownership
//! (`N51` rule 7); this static rule judges declared write scopes (`F28-Q51`).

use std::collections::{BTreeSet, HashMap, HashSet};

use ikore_contracts::identity::AgentId;
use ikore_contracts::pipeline_file::{LinkKind, PathScopeV1, PipelineFileV1, RetriggerPolicy};
use ikore_contracts::validation::ContractViolation;

/// The folders a write scope reaches, as the toolbox matches them.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Folders {
    Everything,
    /// Lower-cased folder prefixes without trailing slashes.
    Prefixes(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Extensions {
    Any,
    /// Lower-cased extensions without leading dots.
    Only(BTreeSet<String>),
}

/// Where one agent may write; `None` when it writes nowhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WriteFootprint {
    folders: Folders,
    extensions: Extensions,
    /// A name the analysis cannot compare (an 8.3 short name): overlaps every other footprint.
    uncertain: bool,
}

/// A segment such as `PROGRA~1` or `SRC~2.RS` may be a short alias of another folder.
fn may_be_short_name(segment: &str) -> bool {
    let (stem, _) = segment.split_once('.').unwrap_or((segment, ""));
    match stem.split_once('~') {
        Some((head, digits)) => {
            !head.is_empty()
                && head.chars().count() <= 6
                && !digits.is_empty()
                && digits.bytes().all(|b| b.is_ascii_digit())
        }
        None => false,
    }
}

impl WriteFootprint {
    /// The footprint of a write scope, or `None` when the toolbox would let it write nothing.
    pub(crate) fn of(scope: &PathScopeV1) -> Option<Self> {
        let mut prefixes = Vec::new();
        let mut everything = false;
        let mut uncertain = false;
        for folder in &scope.folders {
            if folder == "." || folder == "**" {
                everything = true;
                continue;
            }
            let trimmed = folder.trim_end_matches('/');
            // The toolbox compares a normalized path against the raw folder: a folder that is
            // not itself a valid relative path (backslashes, `.` segments, trailing dots or
            // spaces) can never prefix one, so it grants nothing.
            if trimmed.contains('\\')
                || crate::orchestration::RelativeSourcePath::new(trimmed).is_err()
            {
                continue;
            }
            if trimmed.split('/').any(may_be_short_name) {
                uncertain = true;
            }
            prefixes.push(trimmed.to_lowercase());
        }
        let folders = if everything {
            Folders::Everything
        } else if prefixes.is_empty() {
            return None;
        } else {
            Folders::Prefixes(prefixes)
        };
        let extensions = if scope.extensions.is_empty() {
            Extensions::Any
        } else {
            let set: BTreeSet<String> = scope
                .extensions
                .iter()
                .map(|extension| extension.trim_start_matches('.').to_lowercase())
                .filter(|extension| !extension.is_empty())
                .collect();
            if set.is_empty() {
                return None;
            }
            Extensions::Only(set)
        };
        Some(Self {
            folders,
            extensions,
            uncertain,
        })
    }

    /// True unless the two footprints can be shown never to reach the same file.
    pub(crate) fn overlaps(&self, other: &Self) -> bool {
        if self.uncertain || other.uncertain {
            return true;
        }
        let folders = match (&self.folders, &other.folders) {
            (Folders::Everything, _) | (_, Folders::Everything) => true,
            (Folders::Prefixes(left), Folders::Prefixes(right)) => left.iter().any(|a| {
                right.iter().any(|b| {
                    a == b
                        || b.strip_prefix(a.as_str())
                            .is_some_and(|rest| rest.starts_with('/'))
                        || a.strip_prefix(b.as_str())
                            .is_some_and(|rest| rest.starts_with('/'))
                })
            }),
        };
        let extensions = match (&self.extensions, &other.extensions) {
            (Extensions::Any, _) | (_, Extensions::Any) => true,
            (Extensions::Only(left), Extensions::Only(right)) => !left.is_disjoint(right),
        };
        folders && extensions
    }
}

/// The ordering of one pipeline's agents and what may run at the same time.
#[derive(Debug, Clone)]
pub struct PipelineGraph {
    ids: Vec<AgentId>,
    /// Forward successors of each agent, by index.
    successors: Vec<Vec<usize>>,
    /// Forward predecessors of each agent, by index (a join has several).
    predecessors: Vec<Vec<usize>>,
    /// Every agent reachable from each agent through forward links (itself excluded).
    downstream: Vec<HashSet<usize>>,
    /// A topological order of the forward graph; empty when it has a cycle.
    order: Vec<usize>,
}

impl PipelineGraph {
    /// Builds the graph of a file whose references `PipelineFileV1::validate` already checked;
    /// unknown agents in links are ignored here.
    pub fn new(file: &PipelineFileV1) -> Self {
        // Agents first, then the host's action nodes (`N46`): an agent keeps its index.
        let ids: Vec<AgentId> = file
            .agents
            .iter()
            .map(|agent| agent.id.clone())
            .chain(file.actions.iter().map(|action| action.id.clone()))
            .collect();
        let index: HashMap<&AgentId, usize> =
            ids.iter().enumerate().map(|(at, id)| (id, at)).collect();
        let mut successors = vec![Vec::new(); ids.len()];
        let mut predecessors = vec![Vec::new(); ids.len()];
        for link in &file.links {
            if link.kind != LinkKind::Forward {
                continue;
            }
            if let (Some(&from), Some(&to)) = (index.get(&link.from), index.get(&link.to))
                && from != to
                && !successors[from].contains(&to)
            {
                successors[from].push(to);
                predecessors[to].push(from);
            }
        }
        let order = topological_order(&successors, &predecessors);
        let downstream = (0..ids.len())
            .map(|start| reachable(&successors, start))
            .collect();
        Self {
            ids,
            successors,
            predecessors,
            downstream,
            order,
        }
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    pub fn id(&self, index: usize) -> &AgentId {
        &self.ids[index]
    }

    pub fn index_of(&self, id: &str) -> Option<usize> {
        self.ids
            .iter()
            .position(|candidate| candidate.as_str() == id)
    }

    pub fn predecessors(&self, index: usize) -> &[usize] {
        &self.predecessors[index]
    }

    pub fn successors(&self, index: usize) -> &[usize] {
        &self.successors[index]
    }

    /// A topological order of the agents (empty when the forward links form a cycle).
    pub fn order(&self) -> &[usize] {
        &self.order
    }

    /// True when `later` waits, directly or not, for `earlier`.
    pub fn is_downstream(&self, earlier: usize, later: usize) -> bool {
        self.downstream[earlier].contains(&later)
    }

    /// Two agents of one execution may run at the same time when neither waits for the other.
    pub fn may_run_together(&self, left: usize, right: usize) -> bool {
        left != right && !self.is_downstream(left, right) && !self.is_downstream(right, left)
    }

    /// The agent and everything downstream of it: what a partial re-run redoes (`N65`).
    pub fn with_downstream(&self, index: usize) -> BTreeSet<usize> {
        let mut out: BTreeSet<usize> = self.downstream[index].iter().copied().collect();
        out.insert(index);
        out
    }
}

fn reachable(successors: &[Vec<usize>], start: usize) -> HashSet<usize> {
    let mut seen = HashSet::new();
    let mut stack = successors[start].clone();
    while let Some(next) = stack.pop() {
        if seen.insert(next) {
            stack.extend(successors[next].iter().copied());
        }
    }
    seen.remove(&start);
    seen
}

fn topological_order(successors: &[Vec<usize>], predecessors: &[Vec<usize>]) -> Vec<usize> {
    let mut waiting: Vec<usize> = predecessors.iter().map(Vec::len).collect();
    let mut ready: Vec<usize> = (0..successors.len())
        .filter(|&at| waiting[at] == 0)
        .rev()
        .collect();
    let mut order = Vec::with_capacity(successors.len());
    while let Some(next) = ready.pop() {
        order.push(next);
        for &after in successors[next].iter().rev() {
            waiting[after] -= 1;
            if waiting[after] == 0 {
                ready.push(after);
            }
        }
    }
    if order.len() == successors.len() {
        order
    } else {
        Vec::new()
    }
}

/// The checks that need the whole graph. `PipelineFileV1::validate` must pass first.
pub fn validate_graph(file: &PipelineFileV1) -> Vec<ContractViolation> {
    let graph = PipelineGraph::new(file);
    let mut violations = Vec::new();
    let index: HashMap<&str, usize> = (0..graph.len())
        .map(|at| (graph.id(at).as_str(), at))
        .collect();

    // Calling and waiting needs a CLI that resumes its session (`N111`, `F28-Q45`).
    for (at, agent) in file.agents.iter().enumerate() {
        if agent.calls.is_empty() && agent.permissions.consult_agents.is_empty() {
            continue;
        }
        let resumes = agent.agent.transport == ikore_contracts::custom_pipeline::StepTransport::Cli
            && agent
                .agent
                .backend
                .as_deref()
                .and_then(ikore_terminal::CliBackend::parse)
                .is_some_and(|backend| {
                    ikore_terminal::resume_capability(backend).can_resume_pipeline_session
                });
        if !resumes {
            let path = if agent.calls.is_empty() {
                format!("agents[{at}].permissions.consultAgents")
            } else {
                format!("agents[{at}].calls")
            };
            violations.push(ContractViolation::new(
                "pipeline_file.call_needs_resume",
                path,
                format!(
                    "`{}` waits for an answer but its CLI cannot resume the session. Choose a CLI that resumes sessions.",
                    agent.id
                ),
            ));
        }
    }

    // An action node acts on what came before it: it needs a predecessor (`N46`). A commit
    // takes every file the execution holds, so no agent that writes may run beside it.
    for (at, action) in file.actions.iter().enumerate() {
        let Some(&me) = index.get(action.id.as_str()) else {
            continue;
        };
        if graph.predecessors(me).is_empty() {
            violations.push(ContractViolation::new(
                "pipeline_file.action_without_predecessor",
                format!("actions[{at}]"),
                format!(
                    "`{}` acts on what comes before it; link a node into it.",
                    action.id
                ),
            ));
        }
        if action.action != ikore_contracts::pipeline_file::ActionNodeKind::Commit {
            continue;
        }
        for agent in &file.agents {
            let Some(&writer) = index.get(agent.id.as_str()) else {
                continue;
            };
            if !agent.permissions.write_files.folders.is_empty()
                && !graph.is_downstream(writer, me)
                && !graph.is_downstream(me, writer)
            {
                violations.push(ContractViolation::new(
                    "pipeline_file.commit_beside_writer",
                    format!("actions[{at}]"),
                    format!(
                        "`{}` would commit while `{}` may still be writing; link `{}` before or after it.",
                        action.id, agent.id, agent.id
                    ),
                ));
            }
        }
    }

    // A wait for checks follows the pull request whose checks it waits for (`N127`).
    for (at, action) in file.actions.iter().enumerate() {
        if action.action != ikore_contracts::pipeline_file::ActionNodeKind::WaitChecks {
            continue;
        }
        let Some(&me) = index.get(action.id.as_str()) else {
            continue;
        };
        let after_pull_request = file.actions.iter().any(|other| {
            other.action == ikore_contracts::pipeline_file::ActionNodeKind::PullRequest
                && index
                    .get(other.id.as_str())
                    .is_some_and(|&pr| graph.is_downstream(pr, me))
        });
        if !after_pull_request {
            violations.push(ContractViolation::new(
                "pipeline_file.wait_checks_without_pull_request",
                format!("actions[{at}]"),
                format!(
                    "`{}` waits for the checks of a pull request; link it after a pull request node.",
                    action.id
                ),
            ));
        }
    }

    if graph.order().is_empty() && !graph.is_empty() {
        // Report the first forward link whose target is still waiting in the cycle.
        let mut waiting: Vec<usize> = (0..graph.len())
            .map(|at| graph.predecessors(at).len())
            .collect();
        let mut stack: Vec<usize> = (0..graph.len()).filter(|&at| waiting[at] == 0).collect();
        while let Some(next) = stack.pop() {
            for &after in graph.successors(next) {
                waiting[after] -= 1;
                if waiting[after] == 0 {
                    stack.push(after);
                }
            }
        }
        if let Some((at, link)) = file.links.iter().enumerate().find(|(_, link)| {
            link.kind == LinkKind::Forward
                && index
                    .get(link.from.as_str())
                    .zip(index.get(link.to.as_str()))
                    .is_some_and(|(&from, &to)| waiting[from] > 0 && waiting[to] > 0)
        }) {
            violations.push(ContractViolation::new(
                "pipeline_file.cycle",
                format!("links[{at}]"),
                format!(
                    "The link from `{}` to `{}` closes a cycle; only a reviewer may send work back to its author.",
                    link.from, link.to
                ),
            ));
        }
    }

    for (at, link) in file.links.iter().enumerate() {
        if link.kind != LinkKind::ReviewerReturnsToAuthor {
            continue;
        }
        if let (Some(&reviewer), Some(&author)) =
            (index.get(link.from.as_str()), index.get(link.to.as_str()))
            && !graph.is_downstream(author, reviewer)
        {
            violations.push(ContractViolation::new(
                "pipeline_file.reviewer_return_not_upstream",
                format!("links[{at}].to"),
                format!(
                    "`{}` can only send work back to an agent it comes after; `{}` is not upstream of it.",
                    link.from, link.to
                ),
            ));
        }
    }

    let footprints: Vec<Option<WriteFootprint>> = file
        .agents
        .iter()
        .map(|agent| WriteFootprint::of(&agent.permissions.write_files))
        .collect();
    let mut reported = HashSet::new();
    for left in 0..file.agents.len() {
        for right in (left + 1)..file.agents.len() {
            if !graph.may_run_together(left, right) {
                continue;
            }
            if let (Some(a), Some(b)) = (&footprints[left], &footprints[right])
                && a.overlaps(b)
                && reported.insert(right)
            {
                violations.push(ContractViolation::new(
                    "pipeline_file.parallel_write_scopes_overlap",
                    format!("agents[{right}].permissions.writeFiles"),
                    format!(
                        "`{}` and `{}` can run at the same time and may write the same files; give them disjoint write scopes or link one after the other.",
                        file.agents[left].id, file.agents[right].id
                    ),
                ));
            }
        }
    }

    if file.retrigger == RetriggerPolicy::Parallel
        && let Some(writer) = footprints.iter().position(Option::is_some)
    {
        violations.push(ContractViolation::new(
            "pipeline_file.parallel_retrigger_writes",
            "retrigger",
            format!(
                "Two runs of this pipeline would write the same files through `{}`; parallel runs need agents that write nothing. Use `queue` or `cancel_previous`.",
                file.agents[writer].id
            ),
        ));
    }
    violations
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    reason = "Graph unit tests build fixed pipelines and assert exact verdicts."
)]
mod tests {
    use super::*;

    fn scope(folders: &[&str], extensions: &[&str]) -> PathScopeV1 {
        PathScopeV1 {
            folders: folders.iter().map(|f| (*f).to_owned()).collect(),
            extensions: extensions.iter().map(|e| (*e).to_owned()).collect(),
        }
    }

    fn overlap(a: (&[&str], &[&str]), b: (&[&str], &[&str])) -> bool {
        let a = WriteFootprint::of(&scope(a.0, a.1));
        let b = WriteFootprint::of(&scope(b.0, b.1));
        match (a, b) {
            (Some(a), Some(b)) => a.overlaps(&b),
            _ => false,
        }
    }

    #[test]
    fn disjointness_follows_the_toolbox_matching_and_windows_names() {
        // `rs` and `.rs` are one extension.
        assert!(overlap((&["src"], &["rs"]), (&["src"], &[".rs"])));
        // A sibling folder with a similar prefix is a different folder.
        assert!(!overlap((&["src"], &[]), (&["src2"], &[])));
        assert!(!overlap((&["src/app"], &[]), (&["src/apple"], &[])));
        // A parent covers its children; the root covers everything.
        assert!(overlap((&["src"], &[]), (&["src/app"], &[])));
        assert!(overlap((&["."], &[]), (&["docs"], &["md"])));
        assert!(overlap((&["**"], &[]), (&["docs"], &[])));
        // Without folders, or with only dead entries, nothing is written.
        assert!(!overlap((&[], &["rs"]), (&["."], &[])));
        assert!(!overlap((&["./src"], &[]), (&["src"], &[])));
        assert!(!overlap((&["src\\app"], &[]), (&["src"], &[])));
        // Windows names compare without case.
        assert!(overlap((&["Src"], &[]), (&["src/app"], &[])));
        assert!(overlap((&["docs"], &["MD"]), (&["DOCS"], &["md"])));
        // Different extensions in one folder never meet.
        assert!(!overlap((&["src"], &["rs"]), (&["src"], &["md"])));
        // An 8.3 short name cannot be compared, so it overlaps.
        assert!(overlap((&["PROGRA~1"], &[]), (&["docs"], &[])));
        // Trailing slashes are the same folder.
        assert!(overlap((&["src/"], &[]), (&["src"], &["rs"])));
    }

    fn file(yaml: &str) -> PipelineFileV1 {
        crate::pipeline_files::read_contract(yaml.as_bytes())
            .unwrap()
            .file
    }

    const DIAMOND: &str = "\
schemaVersion: 1
name: Diamond
agents:
  - {id: plan, instructions: Plan., agent: {transport: cli, backend: codex, model: m}}
  - id: docs
    instructions: Docs.
    agent: {transport: cli, backend: codex, model: m}
    permissions: {writeFiles: {folders: [docs]}}
  - id: code
    instructions: Code.
    agent: {transport: cli, backend: codex, model: m}
    permissions: {writeFiles: {folders: [src]}}
  - {id: join, instructions: Join., agent: {transport: cli, backend: codex, model: m}}
links:
  - {from: plan, to: docs, kind: forward}
  - {from: plan, to: code, kind: forward}
  - {from: docs, to: join, kind: forward}
  - {from: code, to: join, kind: forward}
input: {delivery: [plan], trigger: {kind: manual}}
";

    #[test]
    fn two_branches_and_a_join_order_the_agents() {
        let parsed = file(DIAMOND);
        assert!(validate_graph(&parsed).is_empty());
        let graph = PipelineGraph::new(&parsed);
        let order: Vec<&str> = graph
            .order()
            .iter()
            .map(|&at| graph.id(at).as_str())
            .collect();
        assert_eq!(order.first(), Some(&"plan"));
        assert_eq!(order.last(), Some(&"join"));
        assert!(graph.may_run_together(1, 2));
        assert!(!graph.may_run_together(0, 3));
        assert_eq!(graph.predecessors(3), &[1, 2]);
        assert_eq!(
            graph.with_downstream(1).into_iter().collect::<Vec<_>>(),
            vec![1, 3]
        );
    }

    #[test]
    fn overlapping_parallel_writers_and_parallel_retriggers_are_refused() {
        let crossing = DIAMOND.replacen("folders: [src]", "folders: [Docs/api]", 1);
        let found = validate_graph(&file(&crossing));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].code, "pipeline_file.parallel_write_scopes_overlap");
        assert_eq!(found[0].path, "agents[2].permissions.writeFiles");

        // Linking the two writers one after the other makes the same scopes valid.
        let sequential = crossing.replacen(
            "  - {from: plan, to: code, kind: forward}",
            "  - {from: docs, to: code, kind: forward}",
            1,
        );
        assert!(validate_graph(&file(&sequential)).is_empty());

        let parallel = DIAMOND.replacen("name: Diamond", "name: Diamond\nretrigger: parallel", 1);
        let found = validate_graph(&file(&parallel));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].code, "pipeline_file.parallel_retrigger_writes");
    }

    #[test]
    fn forward_cycles_are_refused_and_returns_must_point_upstream() {
        let cycle = DIAMOND.replacen(
            "input:",
            "  - {from: join, to: plan, kind: forward}\ninput:",
            1,
        );
        let found = validate_graph(&file(&cycle));
        assert!(
            found.iter().any(|v| v.code == "pipeline_file.cycle"),
            "{found:?}"
        );

        let backwards = "\
schemaVersion: 1
name: Loop
agents:
  - id: author
    instructions: Write.
    agent: {transport: cli, backend: codex, model: m}
    loop: {enabled: true, sessionMode: same_session, triggers: {reviewerRejected: true}}
  - {id: reviewer, instructions: Review., agent: {transport: cli, backend: codex, model: m}}
links:
  - {from: reviewer, to: author, kind: reviewer_returns_to_author}
input: {delivery: [author], trigger: {kind: manual}}
";
        let found = validate_graph(&file(backwards));
        assert!(
            found
                .iter()
                .any(|v| v.code == "pipeline_file.reviewer_return_not_upstream"),
            "{found:?}"
        );
        let upstream = backwards.replacen(
            "links:\n",
            "links:\n  - {from: author, to: reviewer, kind: forward}\n",
            1,
        );
        assert!(validate_graph(&file(&upstream)).is_empty());
    }
}
