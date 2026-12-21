//! What an execution of a repository pipeline is made of, and the output contract of one node.
//!
//! An execution pins the definition revision it started from (`N66`). Every agent is a node; a
//! node's answer becomes the artifacts its outgoing links name and nothing else (`N15`):
//!
//! - no typed link and not the exporter: the answer is text, handed to each linked agent;
//! - exactly one typed artifact and not the exporter: the whole answer is that artifact;
//! - otherwise: a JSON object with one key per artifact name, `message` when the agent exports
//!   the pipeline's output (`N62`), and an optional `text` for untyped links.
//!
//! A JSON artifact is validated against its declared schema. An agent that produces a summary
//! ends its answer with one line `SUMMARY {"action":…,"where":…,"nextStep":…}` (`N114`); the
//! host records it without another model call.

use std::collections::{BTreeMap, BTreeSet};

use ikore_contracts::app_actions::AppActionKind;
use ikore_contracts::pipeline_file::{
    AgentBlockV1, ArtifactFormat, LinkKind, OutputFieldKind, PipelineFileV1,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::orchestration::ContentSha256;

/// Line prefix of the optional one-line summary (`N114`).
pub const SUMMARY_PREFIX: &str = "SUMMARY ";
/// Largest answer a node may hand on, like a file the host writes (`1 MiB`).
pub const MAX_NODE_OUTPUT_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionStatus {
    Queued,
    Running,
    Paused,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
}

impl ExecutionStatus {
    pub const fn as_db(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "queued" => Self::Queued,
            "running" => Self::Running,
            "paused" => Self::Paused,
            "completed" => Self::Completed,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            "interrupted" => Self::Interrupted,
            _ => return None,
        })
    }

    /// Queued, running or paused: a new trigger meets it (`N44`).
    pub const fn is_active(self) -> bool {
        matches!(self, Self::Queued | Self::Running | Self::Paused)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeStatus {
    Waiting,
    Running,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
    /// Not run again: a partial re-run kept the output of an earlier execution (`N65`).
    Reused,
}

impl NodeStatus {
    pub const fn as_db(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
            Self::Reused => "reused",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "waiting" => Self::Waiting,
            "running" => Self::Running,
            "completed" => Self::Completed,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            "interrupted" => Self::Interrupted,
            "reused" => Self::Reused,
            _ => return None,
        })
    }

    /// Its output is available to the agents after it.
    pub const fn delivered(self) -> bool {
        matches!(self, Self::Completed | Self::Reused)
    }
}

/// What started an execution. Event triggers carry the key that makes a second delivery of the
/// same event a duplicate instead of a second execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum ExecutionTrigger {
    Manual,
    AppAction { action: AppActionKind },
    DefaultEvent { key: String, payload: String },
    DomainEvent { key: String, payload: String },
}

impl ExecutionTrigger {
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::AppAction { .. } => "app_action",
            Self::DefaultEvent { .. } => "default_event",
            Self::DomainEvent { .. } => "domain_event",
        }
    }

    pub fn key(&self) -> Option<&str> {
        match self {
            Self::DefaultEvent { key, .. } | Self::DomainEvent { key, .. } => Some(key),
            Self::Manual | Self::AppAction { .. } => None,
        }
    }

    pub fn payload(&self) -> Option<&str> {
        match self {
            Self::DefaultEvent { payload, .. } | Self::DomainEvent { payload, .. } => Some(payload),
            Self::Manual | Self::AppAction { .. } => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartPipelineRequest {
    pub project_id: String,
    pub pipeline_id: String,
    /// `None` runs the active branch. Another branch's definitions never run (`N49`).
    #[serde(default)]
    pub branch: Option<String>,
    pub trigger: ExecutionTrigger,
    pub origin: crate::host::policy::JobOrigin,
    /// What the input port delivers (`N3`), sanitized before any agent reads it.
    #[serde(default)]
    pub input: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "outcome")]
pub enum StartPipelineOutcome {
    Started {
        execution_id: String,
        status: ExecutionStatus,
        /// Executions a `cancel_previous` trigger stopped (`N44`).
        cancelled: Vec<String>,
    },
    /// The same event already started this pipeline.
    Duplicate { execution_id: String },
    Refused {
        reason: super::registry::NotRunnable,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeRunView {
    pub id: String,
    pub agent_id: String,
    pub run_index: u32,
    /// SHA-256 of the agent block this run used (`N65`).
    pub agent_version: String,
    pub status: NodeStatus,
    pub reused_from: Option<String>,
    pub output_text: Option<String>,
    pub terminal_run_id: Option<String>,
    pub error: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    /// An action node's progress, such as "waiting for checks (3 of 5)" (`I47`).
    #[serde(default)]
    pub progress: Option<String>,
    /// A short warning of an action node, such as GitHub's rate limit (`I47`).
    #[serde(default)]
    pub warning: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactView {
    pub producer_agent: String,
    pub recipient_agent: String,
    pub artifact_type: Option<String>,
    pub format: String,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PipelineExecutionView {
    pub id: String,
    pub project_id: String,
    pub pipeline_id: String,
    pub content_sha256: String,
    pub branch: Option<String>,
    pub status: ExecutionStatus,
    pub trigger_kind: String,
    pub origin: String,
    pub pause_requested: bool,
    pub rerun_of: Option<String>,
    pub rerun_from_agent: Option<String>,
    pub error: Option<String>,
    pub created_at: String,
    pub finished_at: Option<String>,
    /// Every run of every agent, in start order.
    pub nodes: Vec<NodeRunView>,
    pub artifacts: Vec<ArtifactView>,
    pub definition: PipelineFileV1,
}

impl PipelineExecutionView {
    /// The latest run of an agent.
    pub fn node(&self, agent_id: &str) -> Option<&NodeRunView> {
        self.nodes
            .iter()
            .filter(|node| node.agent_id == agent_id)
            .max_by_key(|node| node.run_index)
    }
}

/// SHA-256 of the agent block as the host stores it: the version a run used (`N65`, `N51` r8).
pub fn agent_version(block: &AgentBlockV1) -> String {
    let json = serde_json::to_string(block).unwrap_or_default();
    ContentSha256::of(json.as_bytes()).as_str().to_owned()
}

/// One node of an execution as its run row stores it: an agent, or an action the host runs
/// (`N46`). An action's JSON never reads as an agent block, so no CLI claim takes it.
pub(crate) struct NodeBlock {
    pub(crate) id: String,
    pub(crate) version: String,
    pub(crate) json: String,
}

/// Every node of `file`, agents first, in the order `PipelineGraph` numbers them.
pub(crate) fn node_blocks(file: &PipelineFileV1) -> Vec<NodeBlock> {
    let agents = file.agents.iter().map(|block| NodeBlock {
        id: block.id.as_str().to_owned(),
        version: agent_version(block),
        json: serde_json::to_string(block).unwrap_or_default(),
    });
    let actions = file.actions.iter().map(|action| {
        let json = serde_json::to_string(action).unwrap_or_default();
        NodeBlock {
            id: action.id.as_str().to_owned(),
            version: ContentSha256::of(json.as_bytes()).as_str().to_owned(),
            json,
        }
    });
    agents.chain(actions).collect()
}

/// One piece of a node's answer for one recipient.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Handoff {
    pub(crate) recipient: String,
    pub(crate) artifact_type: Option<String>,
    pub(crate) format: ArtifactFormat,
    pub(crate) content: String,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct NodeOutputs {
    pub(crate) text: String,
    pub(crate) handoffs: Vec<Handoff>,
    pub(crate) exported: Option<BTreeMap<String, Value>>,
    pub(crate) summary: Option<String>,
}

fn typed_artifacts(file: &PipelineFileV1, agent: &str) -> BTreeSet<String> {
    file.links
        .iter()
        .filter(|link| link.kind == LinkKind::Forward && link.from.as_str() == agent)
        .filter_map(|link| link.artifact.clone())
        .collect()
}

fn is_exporter(file: &PipelineFileV1, agent: &str) -> bool {
    file.output
        .as_ref()
        .is_some_and(|output| output.exporters.iter().any(|id| id.as_str() == agent))
}

fn format_name(format: ArtifactFormat) -> &'static str {
    match format {
        ArtifactFormat::Json => "JSON",
        ArtifactFormat::Markdown => "Markdown",
        ArtifactFormat::Text => "plain text",
    }
}

/// What the system prompt tells one agent to return.
pub(crate) fn output_contract(file: &PipelineFileV1, agent: &AgentBlockV1) -> String {
    let id = agent.id.as_str();
    let typed = typed_artifacts(file, id);
    let exporter = is_exporter(file, id);
    let describe = |name: &str| -> String {
        match file
            .artifact_types
            .iter()
            .find(|artifact| artifact.name == name)
        {
            Some(artifact) => {
                let schema = artifact
                    .json_schema
                    .as_ref()
                    .map(|schema| format!(" matching this JSON schema: {schema}"))
                    .unwrap_or_default();
                format!("`{name}` ({}{schema})", format_name(artifact.format))
            }
            None => format!("`{name}`"),
        }
    };
    let untyped = has_untyped_handoff(file, id);
    let mut text = if typed.is_empty() && !exporter {
        "OUTPUT: Return Markdown. It is handed to the next agents as your result.".to_owned()
    } else if typed.len() == 1 && !exporter && !untyped {
        let name = typed.iter().next().map(String::as_str).unwrap_or_default();
        format!("OUTPUT: Return only the artifact {}.", describe(name))
    } else {
        let mut keys: Vec<String> = typed.iter().map(|name| describe(name)).collect();
        if exporter {
            let fields = file
                .output
                .as_ref()
                .map(|output| {
                    output
                        .message
                        .fields
                        .iter()
                        .map(|field| {
                            format!(
                                "`{}` ({}{})",
                                field.name,
                                match field.kind {
                                    OutputFieldKind::Text => "text",
                                    OutputFieldKind::Number => "number",
                                    OutputFieldKind::Boolean => "boolean",
                                    OutputFieldKind::TextList => "list of texts",
                                },
                                if field.required { ", required" } else { "" }
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_default();
            keys.push(format!(
                "`message`, an object with only these fields: {fields}"
            ));
        }
        format!(
            "OUTPUT: Return only one JSON object with these keys: {}. {}",
            keys.join("; "),
            if untyped {
                "Also add `text`, required: the Markdown result the agents linked without an artifact receive; it must not repeat the artifacts."
            } else {
                "Add `text` for a short Markdown result if useful."
            }
        )
    };
    if !typed.contains(ikore_contracts::pipeline_file::CREATE_FEATURE_PLAN_REVIEW)
        && let Some(author) = file
            .links
            .iter()
            .find(|link| link.kind == LinkKind::ReviewerReturnsToAuthor && link.from.as_str() == id)
    {
        text = format!(
            "OUTPUT: You review the work of `{}`. Return only a JSON verdict: {{\"verdict\": \"pass\" or \"reject\", \"summary\": \"...\", \"findings\": [{{\"id\": \"f1\", \"severity\": \"blocking\" or \"note\", \"message\": \"...\"}}]}}. Reject only for a blocking finding.",
            author.to
        );
    }
    if !agent.permissions.consult_agents.is_empty() {
        let targets = agent
            .permissions
            .consult_agents
            .iter()
            .map(|id| id.as_str())
            .collect::<Vec<_>>();
        let names = file
            .artifact_types
            .iter()
            .map(|t| t.name.as_str())
            .collect::<Vec<_>>();
        text.push_str(&format!(
            "\nYou may ask one of these agents: {}. Choose a declared answer type from {}. End your turn with one line: `CALL {{\"agent\":\"<id>\",\"artifact\":\"<type>\",\"question\":\"...\"}}`. The private answer returns to this session.",
            targets.join(", "),names.join(", ")
        ));
    }
    if !agent.calls.is_empty() {
        let names: Vec<String> = agent
            .calls
            .iter()
            .map(|call| format!("`{}`", call.pipeline))
            .collect();
        text.push_str(&format!(
            "\nYou may call another pipeline and wait for its answer: {}. To call one, end your answer with one line: `CALL {{\"pipeline\": \"<id>\", \"message\": {{...}}}}`. Your turn ends there; the answer reaches you in this same session.",
            names.join(", ")
        ));
    }
    if agent.permissions.ask_developer {
        text.push_str(
            "\nIf you cannot go on without the developer, answer only with one line: `ASK {\"prompt\": \"your question\", \"options\": [{\"label\": \"a suggestion\", \"recommended\": true}]}`. Their answer reaches your next run.",
        );
    }
    if agent.produces_summary {
        text.push_str(&format!(
            "\nEnd with one last line `{SUMMARY_PREFIX}{{\"action\":\"…\",\"where\":\"…\",\"nextStep\":\"…\"}}`."
        ));
    }
    text
}

fn sanitized(text: &str) -> Result<String, String> {
    crate::llm::adapter::sanitize_model_text(text).map_err(|error| error.to_string())
}

/// Strips a code fence a model may wrap JSON in.
fn unfenced(text: &str) -> &str {
    let trimmed = text.trim();
    trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .and_then(|rest| rest.strip_suffix("```"))
        .map_or(trimmed, str::trim)
}

/// The caller receives one artifact of the type approved in the definition.
/// The ordinary graph and export port are absent from this private exchange.
pub(crate) fn consultation_contract(file: &PipelineFileV1) -> Result<String, String> {
    let [t] = file.artifact_types.as_slice() else {
        return Err("Missing consultation type.".into());
    };
    let schema = t
        .json_schema
        .as_ref()
        .map(|s| format!(" matching this JSON schema: {s}"))
        .unwrap_or_default();
    Ok(format!(
        "OUTPUT: Return only the requested artifact `{}` ({}{schema}).",
        t.name,
        format_name(t.format)
    ))
}

pub(crate) fn parse_consultation(
    file: &PipelineFileV1,
    recipient: &str,
    raw: &str,
) -> Result<NodeOutputs, String> {
    let [t] = file.artifact_types.as_slice() else {
        return Err("Missing consultation type.".into());
    };
    let max = ikore_contracts::app_actions::MAX_INBOUND_MESSAGE_BYTES;
    if raw.trim().is_empty() || raw.len() > max {
        return Err(format!("Expected a nonempty answer within {max} bytes."));
    }
    let (format, content) = artifact_content(file, &t.name, value_of(file, &t.name, raw)?)?;
    let value = value_of(file, &t.name, &content)?;
    let text = serde_json::json!({"artifact": t.name, "answer": value}).to_string();
    if text.len() > max {
        return Err(format!("The consultation response exceeds {max} bytes."));
    }
    Ok(NodeOutputs {
        text,
        handoffs: vec![Handoff {
            recipient: recipient.to_owned(),
            artifact_type: Some(t.name.clone()),
            format,
            content,
        }],
        exported: None,
        summary: None,
    })
}

fn artifact_content(
    file: &PipelineFileV1,
    name: &str,
    value: Value,
) -> Result<(ArtifactFormat, String), String> {
    let artifact = file
        .artifact_types
        .iter()
        .find(|artifact| artifact.name == name)
        .ok_or_else(|| format!("The artifact type `{name}` is not declared."))?;
    match artifact.format {
        ArtifactFormat::Json => {
            if let Some(schema) = &artifact.json_schema {
                let validator = jsonschema::validator_for(schema)
                    .map_err(|error| format!("The schema of `{name}` is invalid: {error}"))?;
                let problems: Vec<String> = validator
                    .iter_errors(&value)
                    .take(5)
                    .map(|error| format!("{} at `{}`", error, error.instance_path()))
                    .collect();
                if !problems.is_empty() {
                    return Err(format!(
                        "The artifact `{name}` does not match its schema: {}",
                        problems.join("; ")
                    ));
                }
            }
            Ok((
                ArtifactFormat::Json,
                serde_json::to_string(&value).map_err(|error| error.to_string())?,
            ))
        }
        format => match value {
            Value::String(text) => Ok((format, sanitized(&text)?)),
            _ => Err(format!("The artifact `{name}` must be text.")),
        },
    }
}

fn value_of(file: &PipelineFileV1, name: &str, raw: &str) -> Result<Value, String> {
    let json = file
        .artifact_types
        .iter()
        .any(|artifact| artifact.name == name && artifact.format == ArtifactFormat::Json);
    if json {
        serde_json::from_str(unfenced(raw))
            .map_err(|error| format!("The artifact `{name}` is not valid JSON: {error}"))
    } else {
        Ok(Value::String(raw.trim().to_owned()))
    }
}

/// Splits the optional summary line off a node's answer.
fn split_summary(raw: &str) -> (String, Option<String>) {
    let trimmed = raw.trim_end();
    if let Some(at) = trimmed.rfind('\n') {
        let last = trimmed[at + 1..].trim();
        if let Some(json) = last.strip_prefix(SUMMARY_PREFIX) {
            return (trimmed[..at].to_owned(), Some(json.trim().to_owned()));
        }
    } else if let Some(json) = trimmed.trim().strip_prefix(SUMMARY_PREFIX) {
        return (String::new(), Some(json.trim().to_owned()));
    }
    (raw.to_owned(), None)
}

/// True when a forward link without an artifact leaves `id`.
fn has_untyped_handoff(file: &PipelineFileV1, id: &str) -> bool {
    file.links.iter().any(|link| {
        link.kind == LinkKind::Forward && link.from.as_str() == id && link.artifact.is_none()
    })
}

/// Turns one node's answer into what each linked agent receives, refusing an answer that breaks
/// the contract the prompt stated (the `3B` loop sends it back; until then the node fails).
pub(crate) fn parse_node_output(
    file: &PipelineFileV1,
    agent: &AgentBlockV1,
    raw: &str,
) -> Result<NodeOutputs, String> {
    if raw.len() > MAX_NODE_OUTPUT_BYTES {
        return Err(format!(
            "The answer exceeds {MAX_NODE_OUTPUT_BYTES} bytes and was not handed on."
        ));
    }
    let id = agent.id.as_str();
    let (body, summary) = if agent.produces_summary {
        split_summary(raw)
    } else {
        (raw.to_owned(), None)
    };
    let typed = typed_artifacts(file, id);
    let exporter = is_exporter(file, id);
    // Each artifact reaches only its declared recipients (`N15`): when typed and untyped links
    // leave the same agent, the untyped ones receive only the separate `text`.
    let untyped = has_untyped_handoff(file, id);
    let mut contents: BTreeMap<String, (ArtifactFormat, String)> = BTreeMap::new();
    let mut exported = None;
    let text;
    if typed.is_empty() && !exporter {
        text = sanitized(&body)?;
    } else if typed.len() == 1 && !exporter && !untyped {
        let name = typed.iter().next().cloned().unwrap_or_default();
        let value = value_of(file, &name, &body)?;
        let (format, content) = artifact_content(file, &name, value)?;
        text = content.clone();
        contents.insert(name, (format, content));
    } else {
        let object: serde_json::Map<String, Value> = serde_json::from_str(unfenced(&body))
            .map_err(|error| {
                format!("The answer is not the JSON object the contract asks for: {error}")
            })?;
        let allowed: BTreeSet<&str> = typed
            .iter()
            .map(String::as_str)
            .chain(exporter.then_some("message"))
            .chain(std::iter::once("text"))
            .collect();
        if let Some(extra) = object.keys().find(|key| !allowed.contains(key.as_str())) {
            return Err(format!(
                "The answer has the key `{extra}`, which no link expects."
            ));
        }
        for name in &typed {
            let value = object
                .get(name)
                .cloned()
                .ok_or_else(|| format!("The answer lacks the artifact `{name}`."))?;
            contents.insert(name.clone(), artifact_content(file, name, value)?);
        }
        if exporter {
            let message = object
                .get("message")
                .and_then(Value::as_object)
                .ok_or_else(|| "The answer lacks the exported `message` object.".to_owned())?;
            let fields: BTreeMap<String, Value> = message
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            if let Some(output) = &file.output {
                let violations = output.message.validate_fields(&fields);
                if let Some(violation) = violations.first() {
                    return Err(format!(
                        "The exported message is invalid: {}",
                        violation.message
                    ));
                }
            }
            exported = Some(fields);
        }
        text = match object.get("text") {
            Some(Value::String(text)) => sanitized(text)?,
            Some(_) => return Err("`text` must be a string.".to_owned()),
            None if untyped => {
                return Err(
                    "The answer lacks `text`, which the agents linked without an artifact receive."
                        .to_owned(),
                );
            }
            // Kept for the run's own record only; no link receives it.
            None => sanitized(&body)?,
        };
    }
    let mut handoffs = Vec::new();
    for link in &file.links {
        if link.kind != LinkKind::Forward || link.from.as_str() != id {
            continue;
        }
        let handoff = match &link.artifact {
            Some(name) => {
                let (format, content) = contents
                    .get(name)
                    .cloned()
                    .ok_or_else(|| format!("The artifact `{name}` was not produced."))?;
                Handoff {
                    recipient: link.to.as_str().to_owned(),
                    artifact_type: Some(name.clone()),
                    format,
                    content,
                }
            }
            None => Handoff {
                recipient: link.to.as_str().to_owned(),
                artifact_type: None,
                format: ArtifactFormat::Markdown,
                content: text.clone(),
            },
        };
        handoffs.push(handoff);
    }
    Ok(NodeOutputs {
        text,
        handoffs,
        exported,
        summary,
    })
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    reason = "Output contract tests parse fixed answers."
)]
mod tests {
    use super::*;

    const TYPED: &str = "\
schemaVersion: 1
name: Typed
artifactTypes:
  - name: report
    format: json
    jsonSchema: {type: object, required: [title], properties: {title: {type: string}}, additionalProperties: false}
  - name: notes
    format: markdown
agents:
  - {id: a, instructions: A., agent: {transport: cli, backend: codex, model: m}}
  - {id: b, instructions: B., agent: {transport: cli, backend: codex, model: m}}
  - {id: c, instructions: C., agent: {transport: cli, backend: codex, model: m}}
  - {id: d, instructions: D., agent: {transport: cli, backend: codex, model: m}}
links:
  - {from: a, to: b, kind: forward, artifact: report}
  - {from: a, to: c, kind: forward, artifact: notes}
  - {from: b, to: d, kind: forward, artifact: report}
input: {delivery: [a], trigger: {kind: manual}}
output:
  exporters: [d]
  message:
    fields:
      - {name: title, kind: text, required: true}
";

    fn file() -> PipelineFileV1 {
        crate::pipeline_files::parse_pipeline_file(TYPED.as_bytes())
            .unwrap()
            .file
    }

    #[test]
    fn each_recipient_gets_only_its_own_artifact() {
        let file = file();
        let a = &file.agents[0];
        let found = parse_node_output(
            &file,
            a,
            r#"{"report": {"title": "Docs"}, "notes": "Two pages."}"#,
        )
        .unwrap();
        assert_eq!(found.handoffs.len(), 2);
        assert_eq!(found.handoffs[0].recipient, "b");
        assert_eq!(found.handoffs[0].content, r#"{"title":"Docs"}"#);
        assert_eq!(found.handoffs[1].recipient, "c");
        assert_eq!(found.handoffs[1].content, "Two pages.");

        // A single typed artifact is the whole answer, fences allowed.
        let b = &file.agents[1];
        let found = parse_node_output(&file, b, "```json\n{\"title\": \"T\"}\n```").unwrap();
        assert_eq!(found.handoffs[0].recipient, "d");
    }

    #[test]
    fn a_broken_contract_is_refused() {
        let file = file();
        let a = &file.agents[0];
        assert!(
            parse_node_output(&file, a, "not json")
                .unwrap_err()
                .contains("JSON object")
        );
        assert!(
            parse_node_output(&file, a, r#"{"report": {"title": 3}, "notes": "x"}"#)
                .unwrap_err()
                .contains("does not match its schema")
        );
        assert!(
            parse_node_output(&file, a, r#"{"report": {"title": "x"}}"#)
                .unwrap_err()
                .contains("lacks the artifact `notes`")
        );
        assert!(
            parse_node_output(
                &file,
                a,
                r#"{"report": {"title": "x"}, "notes": "x", "secret": 1}"#
            )
            .unwrap_err()
            .contains("`secret`")
        );
        let d = &file.agents[3];
        assert!(
            parse_node_output(&file, d, r#"{"message": {"title": 1}}"#)
                .unwrap_err()
                .contains("exported message is invalid")
        );
        let found = parse_node_output(&file, d, r#"{"message": {"title": "Done"}}"#).unwrap();
        assert_eq!(found.exported.unwrap()["title"], "Done");
    }

    #[test]
    fn untyped_recipients_never_receive_an_artifact() {
        let yaml = "\
schemaVersion: 1
name: Mixed
artifactTypes:
  - name: report
    format: markdown
agents:
  - {id: a, instructions: A., agent: {transport: cli, backend: codex, model: m}}
  - {id: b, instructions: B., agent: {transport: cli, backend: codex, model: m}}
  - {id: c, instructions: C., agent: {transport: cli, backend: codex, model: m}}
links:
  - {from: a, to: b, kind: forward, artifact: report}
  - {from: a, to: c, kind: forward}
input: {delivery: [a], trigger: {kind: manual}}
";
        let file = crate::pipeline_files::parse_pipeline_file(yaml.as_bytes())
            .unwrap()
            .file;
        let a = &file.agents[0];
        assert!(output_contract(&file, a).contains("`text`, required"));
        // The single artifact is no longer the whole answer: `text` is separate and required.
        assert!(
            parse_node_output(&file, a, r#"{"report": "Secret findings."}"#)
                .unwrap_err()
                .contains("lacks `text`")
        );
        let found = parse_node_output(
            &file,
            a,
            r#"{"report": "Secret findings.", "text": "Docs updated."}"#,
        )
        .unwrap();
        let to_c = found.handoffs.iter().find(|h| h.recipient == "c").unwrap();
        assert_eq!(to_c.content, "Docs updated.");
        assert!(to_c.artifact_type.is_none());
        let to_b = found.handoffs.iter().find(|h| h.recipient == "b").unwrap();
        assert_eq!(to_b.content, "Secret findings.");
    }

    #[test]
    fn the_summary_line_is_split_off() {
        let (body, summary) = split_summary("Did it.\nSUMMARY {\"action\":\"a\"}\n");
        assert_eq!(body, "Did it.");
        assert_eq!(summary.as_deref(), Some("{\"action\":\"a\"}"));
        assert_eq!(split_summary("No summary.").1, None);
    }
}
