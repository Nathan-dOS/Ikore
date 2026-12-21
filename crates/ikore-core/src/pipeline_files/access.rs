//! What a pipeline revision may reach, and whether a new revision reaches further (`F28-Q47`).
//!
//! The developer activates a pipeline for one revision. Its access is kept as an
//! [`ApprovedAccessV1`]: per agent the files it may read and write, the commands, Sky, other
//! agents, the developer, the internet and external MCP servers it may use, and every provider
//! and model its content may be sent to (fallback reserves included); per pipeline the trigger
//! and the exported message. A later revision is compared with it: anything it adds is a
//! widening, and a widening suspends automatic runs until the developer confirms the change
//! (pull, external edit or generic propagation alike). Narrowing alone needs no confirmation.

use std::collections::{BTreeMap, BTreeSet};

use ikore_contracts::custom_pipeline::{
    AgentSkyGrantV1, AgentSkyStructureOp, DEFAULT_SKY_PROPOSAL_LIMIT, DEFAULT_SKY_QUERY_LIMIT,
};
use ikore_contracts::pipeline_file::{
    ActionNodeV1, AgentBlockV1, AgentCallV1, AllowedCommandV1, PathScopeV1, PipelineFileV1,
    PortTrigger,
};
use serde::{Deserialize, Serialize};

/// One place an agent's prompt and repository content may be sent.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataDestination {
    pub transport: String,
    pub backend: Option<String>,
    pub model: Option<String>,
    pub api_route_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAccessV1 {
    pub read_files: PathScopeV1,
    pub write_files: PathScopeV1,
    pub run_commands: Vec<AllowedCommandV1>,
    pub sky: Option<AgentSkyGrantV1>,
    pub consult_agents: Vec<String>,
    pub ask_developer: bool,
    pub internet: bool,
    pub external_mcp: Vec<String>,
    pub allow_cli_subagents: bool,
    pub destinations: Vec<DataDestination>,
    /// Pipelines the agent may start and wait for (`N111`).
    #[serde(default)]
    pub calls: Vec<AgentCallV1>,
}

/// The access a developer approved for one pipeline revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovedAccessV1 {
    pub trigger: PortTrigger,
    pub may_exceed_quota: bool,
    /// Exported message fields; `None` when the pipeline exports nothing.
    pub exported_fields: Option<Vec<String>>,
    pub agents: BTreeMap<String, AgentAccessV1>,
    /// Fingerprints of the host registrations seen at approval, never credentials.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub external_servers: BTreeMap<String, String>,
    /// Steps the host runs for the pipeline: commit, push and pull request, checks (`N46`).
    #[serde(default)]
    pub actions: Vec<ActionNodeV1>,
}

/// One difference between the approved access and a new revision, for the confirmation diff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessChange {
    /// The agent concerned; `None` for the pipeline itself.
    pub agent: Option<String>,
    pub what: String,
    pub before: String,
    pub after: String,
    pub widening: bool,
}

fn destinations(block: &AgentBlockV1) -> Vec<DataDestination> {
    let transport = match block.agent.transport {
        ikore_contracts::custom_pipeline::StepTransport::Cli => "cli",
        ikore_contracts::custom_pipeline::StepTransport::Api => "api",
    };
    let mut out = BTreeSet::new();
    out.insert(DataDestination {
        transport: transport.to_owned(),
        backend: block.agent.backend.clone(),
        model: block.agent.model.clone(),
        api_route_id: block.agent.api_route_id.clone(),
    });
    if block.fallback.enabled {
        for reserve in &block.fallback.reserves {
            out.insert(DataDestination {
                transport: "cli".to_owned(),
                backend: Some(reserve.backend.trim().to_owned()),
                model: Some(reserve.model.trim().to_owned()),
                api_route_id: None,
            });
        }
    }
    // The checkpoint's Visualizer reads the agent's output: its model is a data destination too
    // (`N228`, `F28-Q47`), so adding or changing it needs the developer's confirmation.
    if let Some(visualizer) = block
        .checkpoint
        .as_ref()
        .and_then(|checkpoint| checkpoint.visualizer.as_ref())
    {
        out.insert(DataDestination {
            transport: match visualizer.transport {
                ikore_contracts::custom_pipeline::StepTransport::Cli => "cli",
                ikore_contracts::custom_pipeline::StepTransport::Api => "api",
            }
            .to_owned(),
            backend: visualizer.backend.clone(),
            model: visualizer.model.clone(),
            api_route_id: visualizer.api_route_id.clone(),
        });
    }
    out.into_iter().collect()
}

impl ApprovedAccessV1 {
    pub fn of(file: &PipelineFileV1) -> Self {
        let agents = file
            .agents
            .iter()
            .map(|block| {
                let permissions = &block.permissions;
                (
                    block.id.as_str().to_owned(),
                    AgentAccessV1 {
                        read_files: permissions.read_files.clone(),
                        write_files: permissions.write_files.clone(),
                        run_commands: permissions.run_commands.clone(),
                        sky: permissions.sky.clone(),
                        consult_agents: permissions
                            .consult_agents
                            .iter()
                            .map(|agent| agent.as_str().to_owned())
                            .collect(),
                        ask_developer: permissions.ask_developer,
                        internet: permissions.internet,
                        external_mcp: permissions.external_mcp.clone(),
                        allow_cli_subagents: block.allow_cli_subagents,
                        destinations: destinations(block),
                        calls: block.calls.clone(),
                    },
                )
            })
            .collect();
        Self {
            trigger: file.input.trigger.clone(),
            may_exceed_quota: file.may_exceed_quota,
            exported_fields: file.output.as_ref().map(|output| {
                output
                    .message
                    .fields
                    .iter()
                    .map(|field| field.name.clone())
                    .collect()
            }),
            agents,
            external_servers: BTreeMap::new(),
            actions: file.actions.clone(),
        }
    }
}

fn lower_folder(folder: &str) -> String {
    folder.trim_end_matches('/').to_lowercase()
}

fn covers_everything(scope: &PathScopeV1) -> bool {
    scope
        .folders
        .iter()
        .any(|folder| folder == "." || folder == "**")
}

/// True when every file `new` may reach, `old` already reached.
pub(crate) fn scope_covers(old: &PathScopeV1, new: &PathScopeV1) -> bool {
    if new.folders.is_empty() {
        return true;
    }
    let folders_covered = covers_everything(old)
        || (!covers_everything(new)
            && new.folders.iter().all(|folder| {
                let folder = lower_folder(folder);
                old.folders.iter().map(|old| lower_folder(old)).any(|old| {
                    folder == old
                        || folder
                            .strip_prefix(old.as_str())
                            .is_some_and(|rest| rest.starts_with('/'))
                })
            }));
    let normalize = |scope: &PathScopeV1| -> BTreeSet<String> {
        scope
            .extensions
            .iter()
            .map(|extension| extension.trim_start_matches('.').to_lowercase())
            .collect()
    };
    let extensions_covered = old.extensions.is_empty()
        || (!new.extensions.is_empty() && normalize(new).is_subset(&normalize(old)));
    folders_covered && extensions_covered
}

fn limit(value: Option<i64>, default: u32) -> i64 {
    value.unwrap_or(i64::from(default))
}

fn subset<T: PartialEq>(left: &[T], right: &[T]) -> bool {
    left.iter().all(|item| right.contains(item))
}

fn sky_covers(old: Option<&AgentSkyGrantV1>, new: Option<&AgentSkyGrantV1>) -> bool {
    match (old, new) {
        (_, None) => true,
        (None, Some(_)) => false,
        (Some(old), Some(new)) => {
            subset(&new.search_types, &old.search_types)
                && (!new.read_star || old.read_star)
                && subset(&new.propose_star_kinds, &old.propose_star_kinds)
                && subset(&new.delete_star_kinds, &old.delete_star_kinds)
                && subset(&new.structure_types, &old.structure_types)
                && subset(&structure_ops(new), &structure_ops(old))
                && limit(new.query_limit, DEFAULT_SKY_QUERY_LIMIT)
                    <= limit(old.query_limit, DEFAULT_SKY_QUERY_LIMIT)
                && limit(new.proposal_limit, DEFAULT_SKY_PROPOSAL_LIMIT)
                    <= limit(old.proposal_limit, DEFAULT_SKY_PROPOSAL_LIMIT)
                && new.stage == old.stage
        }
    }
}

/// The Constellation operations a grant gives; none named means all three.
fn structure_ops(grant: &AgentSkyGrantV1) -> Vec<AgentSkyStructureOp> {
    if grant.structure_ops.is_empty() {
        vec![
            AgentSkyStructureOp::Ensure,
            AgentSkyStructureOp::Inspect,
            AgentSkyStructureOp::SetProse,
        ]
    } else {
        grant.structure_ops.clone()
    }
}

fn describe<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

fn trigger_is_manual(trigger: &PortTrigger) -> bool {
    matches!(trigger, PortTrigger::Manual)
}

/// Every difference between `old` and `new`; a change is a widening when `new` reaches
/// something `old` did not.
pub fn access_changes(old: &ApprovedAccessV1, new: &ApprovedAccessV1) -> Vec<AccessChange> {
    let mut changes = Vec::new();
    let mut push = |agent: Option<&str>, what: &str, before: String, after: String, widening| {
        if before != after {
            changes.push(AccessChange {
                agent: agent.map(str::to_owned),
                what: what.to_owned(),
                before,
                after,
                widening,
            });
        }
    };
    if old.trigger != new.trigger {
        // Any new automatic start is a widening; going back to manual is not.
        push(
            None,
            "trigger",
            describe(&old.trigger),
            describe(&new.trigger),
            !trigger_is_manual(&new.trigger),
        );
    }
    push(
        None,
        "mayExceedQuota",
        old.may_exceed_quota.to_string(),
        new.may_exceed_quota.to_string(),
        new.may_exceed_quota && !old.may_exceed_quota,
    );
    let exported_widening = match (&old.exported_fields, &new.exported_fields) {
        (_, None) => false,
        (None, Some(_)) => true,
        (Some(old), Some(new)) => new.iter().any(|field| !old.contains(field)),
    };
    push(
        None,
        "output",
        describe(&old.exported_fields),
        describe(&new.exported_fields),
        exported_widening,
    );
    // A host step the approved revision did not run, or runs differently, reaches further: a
    // commit, a push and pull request, a wait on GitHub (`N46`).
    push(
        None,
        "actions",
        describe(&old.actions),
        describe(&new.actions),
        new.actions
            .iter()
            .any(|action| !old.actions.contains(action)),
    );
    for (agent, after) in &new.agents {
        let Some(before) = old.agents.get(agent) else {
            push(Some(agent), "agent", String::new(), describe(after), true);
            continue;
        };
        let id = Some(agent.as_str());
        push(
            id,
            "readFiles",
            describe(&before.read_files),
            describe(&after.read_files),
            !scope_covers(&before.read_files, &after.read_files),
        );
        push(
            id,
            "writeFiles",
            describe(&before.write_files),
            describe(&after.write_files),
            !scope_covers(&before.write_files, &after.write_files),
        );
        push(
            id,
            "runCommands",
            describe(&before.run_commands),
            describe(&after.run_commands),
            after
                .run_commands
                .iter()
                .any(|command| !before.run_commands.contains(command)),
        );
        push(
            id,
            "sky",
            describe(&before.sky),
            describe(&after.sky),
            !sky_covers(before.sky.as_ref(), after.sky.as_ref()),
        );
        push(
            id,
            "consultAgents",
            describe(&before.consult_agents),
            describe(&after.consult_agents),
            after
                .consult_agents
                .iter()
                .any(|agent| !before.consult_agents.contains(agent)),
        );
        push(
            id,
            "askDeveloper",
            before.ask_developer.to_string(),
            after.ask_developer.to_string(),
            after.ask_developer && !before.ask_developer,
        );
        push(
            id,
            "internet",
            before.internet.to_string(),
            after.internet.to_string(),
            after.internet && !before.internet,
        );
        push(
            id,
            "externalMcp",
            describe(&before.external_mcp),
            describe(&after.external_mcp),
            after
                .external_mcp
                .iter()
                .any(|server| !before.external_mcp.contains(server)),
        );
        push(
            id,
            "allowCliSubagents",
            before.allow_cli_subagents.to_string(),
            after.allow_cli_subagents.to_string(),
            after.allow_cli_subagents && !before.allow_cli_subagents,
        );
        push(
            id,
            "calls",
            describe(&before.calls),
            describe(&after.calls),
            after.calls.iter().any(|call| !before.calls.contains(call)),
        );
        push(
            id,
            "destinations",
            describe(&before.destinations),
            describe(&after.destinations),
            after
                .destinations
                .iter()
                .any(|destination| !before.destinations.contains(destination)),
        );
    }
    for agent in old.agents.keys() {
        if !new.agents.contains_key(agent) {
            push(
                Some(agent),
                "agent",
                describe(&old.agents[agent]),
                String::new(),
                false,
            );
        }
    }
    changes
}

/// True when the change list holds anything that needs the developer's confirmation.
pub fn widens(changes: &[AccessChange]) -> bool {
    changes.iter().any(|change| change.widening)
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    reason = "Access unit tests compare fixed revisions."
)]
mod tests {
    use super::*;

    const BASE: &str = "\
schemaVersion: 1
name: Docs
agents:
  - id: writer
    instructions: Write.
    agent: {transport: cli, backend: codex, model: gpt-5}
    permissions:
      readFiles: {folders: [docs]}
      writeFiles: {folders: [docs], extensions: [md]}
input: {delivery: [writer], trigger: {kind: manual}}
";

    fn access(yaml: &str) -> ApprovedAccessV1 {
        ApprovedAccessV1::of(
            &crate::pipeline_files::parse_pipeline_file(yaml.as_bytes())
                .unwrap()
                .file,
        )
    }

    fn widening(after: &str) -> Vec<String> {
        access_changes(&access(BASE), &access(after))
            .into_iter()
            .filter(|change| change.widening)
            .map(|change| change.what)
            .collect()
    }

    #[test]
    fn narrowing_and_identical_revisions_need_no_confirmation() {
        assert!(access_changes(&access(BASE), &access(BASE)).is_empty());
        let narrower = BASE.replacen(
            "folders: [docs], extensions: [md]",
            "folders: [docs/api], extensions: [md]",
            1,
        );
        let changes = access_changes(&access(BASE), &access(&narrower));
        assert_eq!(changes.len(), 1);
        assert!(!widens(&changes));
        // Case and a trailing slash do not widen.
        let same = BASE.replacen(
            "readFiles: {folders: [docs]}",
            "readFiles: {folders: [Docs/]}",
            1,
        );
        assert!(!widens(&access_changes(&access(BASE), &access(&same))));
    }

    #[test]
    fn every_new_reach_is_a_widening() {
        let cases = [
            (
                "writeFiles: {folders: [docs], extensions: [md]}",
                "writeFiles: {folders: [docs]}",
                "writeFiles",
            ),
            (
                "writeFiles: {folders: [docs], extensions: [md]}",
                "writeFiles: {folders: [.], extensions: [md]}",
                "writeFiles",
            ),
            (
                "readFiles: {folders: [docs]}",
                "readFiles: {folders: [docs, src]}",
                "readFiles",
            ),
            (
                "readFiles: {folders: [docs]}",
                "readFiles: {folders: [docs]}\n      internet: true",
                "internet",
            ),
            (
                "readFiles: {folders: [docs]}",
                "readFiles: {folders: [docs]}\n      runCommands: [{executable: cargo, args: [test]}]",
                "runCommands",
            ),
            (
                "readFiles: {folders: [docs]}",
                "readFiles: {folders: [docs]}\n      externalMcp: [github]",
                "externalMcp",
            ),
            (
                "readFiles: {folders: [docs]}",
                "readFiles: {folders: [docs]}\n      sky: {searchTypes: [project]}",
                "sky",
            ),
            ("model: gpt-5", "model: gpt-6", "destinations"),
            (
                "trigger: {kind: manual}",
                "trigger: {kind: default_event, event: pulsation_done}",
                "trigger",
            ),
        ];
        for (from, to, what) in cases {
            let after = BASE.replacen(from, to, 1);
            assert!(after != BASE, "fixture did not change: {from}");
            assert_eq!(widening(&after), vec![what.to_owned()], "{to}");
        }
        // A new agent is a widening by itself.
        let added = BASE.replacen(
            "input:",
            "  - {id: second, instructions: Read., agent: {transport: cli, backend: codex, model: gpt-5}}\ninput:",
            1,
        );
        assert_eq!(widening(&added), vec!["agent".to_owned()]);
        // Back to manual is a narrowing.
        let automatic = BASE.replacen(
            "trigger: {kind: manual}",
            "trigger: {kind: default_event, event: pulsation_done}",
            1,
        );
        assert!(!widens(&access_changes(&access(&automatic), &access(BASE))));
    }
}
