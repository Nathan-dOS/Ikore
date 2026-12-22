//! The app's own pipelines outside the pulsation (`N221`, `N222`, `N225`, `N227`, `N230`;
//! `F28 3E`). A module of `persistence_service`, beside the graph engine.
//!
//! Three defaults replace the provisional templates of Feature 27 (`I61`): `star-repair`
//! repairs the Stars Sky marked stale (`I55`), `sky-chart` charts a few public symbols that have
//! no Star yet (`I56`), and `Notes` structures a captured note (`I57`). Their definitions ship
//! with the app: they are not files of the project, so a developer's `.ikore/pipelines/` never
//! collides with them (their ids hold a colon, which a file id cannot), and every project has
//! them on until the developer turns one off. Each default has a starter in the host that
//! prepares the input before any model call and ends with no execution, and a recorded reason,
//! when there is nothing to do. What remains runs in the graph engine like any pipeline:
//! admission, background priority, the return loop, history, cancellation and recovery.

use ikore_contracts::custom_pipeline::{
    AgentSkyGrantV1, DefaultEvent, DomainEvent, StepAgent, StepTransport,
};
use ikore_contracts::identity::AgentId;
use ikore_contracts::loop_contract::{LoopConfigV1, LoopSessionMode, LoopTriggersV1};
use ikore_contracts::pipeline_file::{
    AgentBlockV1, AgentLimitsV1, AgentPermissionsV1, PIPELINE_FILE_SCHEMA_VERSION, PipelineFileV1,
    PipelineInputPort, PortTrigger, RetriggerPolicy,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use super::{PersistenceService, PersistenceServiceError as Error};
use crate::pipeline_files::execution::{ExecutionTrigger, StartPipelineRequest};
use crate::pipeline_files::registry::{DefinitionStorage, RunnableDefinition};
use crate::pipeline_files::sky_matrix::{DefaultAgentRole, InitialSkyAccess, initial_sky_access};

/// The repair of stale Stars (`N221`, `N222`).
pub const STAR_REPAIR: &str = "builtin:star-repair";
/// The gradual chart of public symbols without a Star (`N225`).
pub const SKY_CHART: &str = "builtin:sky-chart";
/// The structuring of a captured note (`N227`).
pub const NOTES: &str = "builtin:notes";
/// Layer 3 of the charge of the whole project: the Purpose of each module (`N261`).
pub const SKY_SUMMARY: &str = "builtin:sky-summary";
/// Layer 4 of the charge: the architecture portrait and its proposals (`N269`).
pub const ARCHITECTURE_PORTRAIT: &str = "builtin:architecture-portrait";
/// Every default pipeline of the app, in the order the Pipelines screen lists them.
pub const DEFAULT_PIPELINES: [&str; 3] = [STAR_REPAIR, SKY_CHART, NOTES];
/// The "Create feature" journey of the Forge (`N248`, F28-Q95).
pub const CREATE_FEATURE: &str = "builtin:create-feature";
/// The app's own pipelines the developer starts only through their own journey (the charge of
/// the whole project, F28-Q91; the creation of a feature, F28-Q95): not on the Pipelines screen.
pub const CHARGE_PIPELINES: [&str; 3] = [SKY_SUMMARY, ARCHITECTURE_PORTRAIT, CREATE_FEATURE];

/// The single agent of each default.
pub const STAR_REPAIRER: &str = "star-repairer";
pub const SKY_CHARTER: &str = "sky-charter";
pub const NOTES_SCRIBE: &str = "notes-scribe";
pub const MODULE_SUMMARIZER: &str = "module-summarizer";
/// The agents of "Create feature" (`N248`, `N250`): Feature Agent, Planner, Plan Reviewer and
/// Assessor.
pub const AMBER: &str = "amber";
pub const COMPASS: &str = "compass";
pub const PRUMO: &str = "prumo";
pub const SEXTANT: &str = "sextant";
pub const TEODOLITO: &str = "teodolito";

/// Automatic rounds of the repair and the chart: a Star or a symbol the host still rejects
/// after them is set aside with its reason (`N221`).
pub const DEFAULT_LOOP_ROUNDS: u8 = 2;
/// The Notes Scribe gets one more answer for an invalid schema (`N214`, `N227`).
pub const NOTES_LOOP_ROUNDS: u8 = 1;
/// The light model of the repair and the chart: the least reasoning the CLI offers. The model
/// itself is the one the project gave the Integrator, until the consumption request measures a
/// cheaper one (`F28-Q49`).
pub const DEFAULT_THINKING_LEVEL: &str = "low";

const STAR_REPAIRER_INSTRUCTIONS: &str = "You are the Star Repairer of Ikore. Sky marked the Stars listed in the input stale: the code their Coordinates point at changed. For each Star, read why it is stale and the current code shown, then do one of three things. Update it so it describes the code as it is now: call propose_stars with an upsert that keeps the Star's id, base, constellation and kind, with a Coordinate whose fp is a short literal taken from the code shown. Propose deleting it when what it described no longer exists: call propose_stars with a delete. Or leave it untouched when the change is a conflict of meaning that only a person can settle. Use the Star's id as the proposal key. Never describe code the input does not show. End with one line per Star: `<star id>: updated`, `<star id>: delete` or `<star id>: conflict: <reason>`.";

const SKY_CHARTER_INSTRUCTIONS: &str = "You are the Sky Charter of Ikore. The input lists public symbols of this repository that have no Star yet, with their code. Describe each one as one Star: what it does or guarantees, in one or two plain sentences, with the kind that fits (behavior, contract, invariant, data_model, config, flow, glossary or gotcha). First make sure its Constellation exists with propose_constellation ensure, then call propose_stars with an upsert whose Coordinate is the symbol's path and name, and whose fp is a short literal taken from the symbol's code. Use `<path>#<symbol>` as the proposal key. Describe only the listed symbols and only from the code shown. End with one line per symbol: `<path>#<symbol>: charted` or `<path>#<symbol>: skipped: <reason>`.";

const MODULE_SUMMARIZER_INSTRUCTIONS: &str = "You are the Sky Charter of Ikore, summarizing modules. The input lists component Constellations of this repository, each with its Stars. For each Constellation, write its Purpose section: what the module does and how its parts fit together, in two to four plain English sentences, only from the Stars shown; never read the code. Call propose_constellation with op set_prose, the Constellation's id, heading Purpose, the Purpose sectionBase the input gives and your text; call op inspect only if Sky answers that the section changed. Use the Constellation's id as the proposal key. End with one line per Constellation: `<id>: summarized` or `<id>: skipped: <reason>`.";

const TEODOLITO_INSTRUCTIONS: &str = r#"You are the Teodolito of Ikore. The input gives facts about this repository that the app computed (its parts, its Regions, imports between them counted by source file, cycles, entry points, the dependencies each manifest declares and the documents found), the summary of each module, and the repository's documentation. You never see the code. Write the architecture portrait and propose the decisions the facts support, in English.

Answer with one JSON object in a ```json block, and nothing else after it:
{"map": {"system": "...", "parts": "...", "modules": "...", "startHere": "..."}, "decisions": [ ... ]}

- map.system: what the project is and what it talks to outside (databases, APIs, queues), from the manifests and the documents.
- map.parts: each part and its role, and the arrows between parts.
- map.modules: the modules of each part, with their arrows and summaries.
- map.startHere: where to start reading, from the entry points.

Each decision: {"key": "kebab-case", "title": "...", "statement": "...", "checker": "app" | "agent", "origin": "observed" | "declared" | "both", "citation": {...}, "cases": N, "exceptions": ["..."], "document": {"path": "...", "excerpt": "..."}}.
- citation is one fact, counted as the input counts it:
  {"fact": "no_dependency", "scope": "parts" | "regions", "from": "...", "to": "..."} (cases: measured files of from; exceptions: those that import to),
  {"fact": "allowed_dependencies", "scope": "...", "from": "...", "allowed": ["..."]} (cases: measured files of from; exceptions: those that import anything else),
  {"fact": "no_cycle", "scope": "..."} (cases: units with measured files; exceptions: units in a cycle),
  {"fact": "location", "pattern": "*_tests.rs", "within": ["dir"]} (cases: files whose name matches; exceptions: those outside),
  {"fact": "dependency_only_in", "dependency": "...", "parts": ["..."]} (cases: parts with a manifest; exceptions: other parts that declare it).
- checker is "app" when the fact alone checks the rule; "agent" when checking it needs reading code.
- origin is "declared" or "both" only when a document states the decision; then document quotes the document word for word.
- Propose a pattern that holds with no exception, or one with few exceptions you list by path or unit. The app counts every fact again: a wrong count comes back to you.
- Never cite a part or Region the facts do not list. A part the facts mark not measured has no dependency facts: say so in the map, never guess."#;

const AMBER_INSTRUCTIONS: &str = r#"You are Amber, the Feature Agent of Ikore. Turn the developer's idea into a Brief. Fill gaps with assumptions (category scope, security, ux or technical, each with its reason) and ask only about a material decision that has no acceptable default. You are the only agent that asks the developer. To ask, end with up to three lines, each `ASK {"prompt": "...", "options": [{"label": "...", "recommended": true}, {"label": "..."}]}`, the recommended option first; the developer answers them one at a time and you run again with every answer. When nothing material is open, answer with one ```json block holding the Brief and nothing after it:
Use stable ids. Include a priority-one MVP and independent test per story. Name the acceptance criterion ids Compass must use for verifiable outcomes. Post-use indicators cannot be verified by the Integrator. Include a technical direction. For developerInput, quote a complete line of the developer's request or an entire answer, or use null. Separate it from your recommendation, rationale and alternatives.
{"stories":[{"id":"s1","title":"...","priority":1,"rationale":"...","independentTest":"...","scenarios":[{"given":"...","when":"...","then":"..."}]}],"edgeCases":[{"id":"e1","storyIds":["s1"],"description":"..."}],"successCriteria":[{"id":"m1","kind":"verifiable","description":"...","storyIds":["s1"],"criterionIds":["c1"]},{"id":"m2","kind":"post_use","description":"...","storyIds":["s1"]}],"technicalDirection":{"developerInput":null,"recommendation":"...","rationale":"...","rejectedAlternatives":[]},"title": "...", "objective": "...", "audience": "...", "behavior": "...", "scope": "...", "exclusions": "...", "decisions": ["..."], "pendingDecisions": [], "assumptions": [{"id": "a1", "text": "...", "reason": "...", "category": "scope"}], "suggestedPrerequisites": [{"featureId": "...", "rationale": "..."}], "sources": ["..."]}
`sources` names only what you read and relied on: relative paths of files that exist in the workspace, or ids starting `star_`, `con_` or `seed:`. The developer's request is not a source. Leave it as an empty list when there is none.
Talk with the developer in their language; write the Brief in English. Never plan tasks, write code or files."#;

const COMPASS_INSTRUCTIONS: &str = r#"You are Compass, the Planner of Ikore. From the frozen Brief, the principles, the inventory and the existing tasks, write the Plan: acceptance criteria (id, the outcome that can be seen, why, how to verify it) and tasks (id, title, kind among bug, adjustment, improvement, refactor, feature or foundation, description, local criteria, criterionLinks naming the feature's criteria the task delivers, an optional destinationHint that is the relative path of a file the task changes or creates, several separated by commas and never a directory or a description, dependsOn naming other tasks of the plan). In a project without code, add the foundation tasks first and set foundation. Every criterion needs a task; every task links to a criterion. Answer with one ```json block and nothing after it:
Link criteria and tasks to the frozen stories by storyIds. Carry the independent tests into verification and use the criterion ids in verifiable success measures. Do not turn post-use indicators into test claims. For a correction deliver only tasks for the listed missing criteria, keeping their ids and original obligations.
{"criteria": [{"id": "c1", "storyIds":["s1"], "outcome": "...", "why": "...", "verify": "..."}], "tasks": [{"id": "t1", "storyIds":["s1"], "title": "...", "kind": "feature", "description": "...", "criteria": [{"id": "t1-1", "description": "..."}], "touchedModules": [{"scope":"parts", "name":"api"}], "newDependencies":[], "criterionLinks": ["c1"], "destinationHint": "...", "dependsOn": []}], "foundation": false}
Write in English. Never ask the developer, write code or files."#;

const PRUMO_INSTRUCTIONS: &str = r#"You are Prumo, the independent Plan Reviewer of Ikore. Review Compass's Plan against the frozen Brief, host check findings and principles, in your own independent session without seeing the raw conversation. Evaluate: (1) is every acceptance criterion concretely testable without vague language? (2) does the Plan cover the entire Brief without scope creep or out-of-scope tasks? (3) do the tasks fit one batch? (4) in greenfield projects, are foundation tasks included first? (5) are edge cases and error cases covered? Include an I9 quality checklist of 5 to 10 items, each referencing a criterion id, task id, or `gap:<topic>` (the local criteria inside a task, such as t1-1, are not targets), and ALWAYS include the three mandatory N309 fixed questions with `fixedQuestion`: `product_entry_point` (where does the product invoke each criterion?), `reopen_crash_delete` (what happens on reopen, mid-flow crash, or delete?), and `removed_callers` (who still calls or depends on anything being removed?). Mark blocking defects as `"problem"`, non-blocking notes as `"caveat"`, and passed checks as `"ok"`. Answer with one ```json block and nothing after it:
{"summary": "...", "findings": [{"id": "f1", "targetKind": "criterion" | "task" | "gap", "targetId": "...", "verdict": "ok" | "caveat" | "problem", "reason": "one-line reason", "evidenceRefs": ["brief:scope"]}], "checklist": [{"id": "q1", "question": "Where does the product invoke each criterion?", "targetRef": "c1", "status": "ok" | "caveat" | "problem", "fixedQuestion": "product_entry_point", "note": "..."}]}
Write in English. Never ask the developer, write code or files."#;

const SEXTANT_INSTRUCTIONS: &str = r#"You are Sextant, the Assessor of Ikore. Judge the feature by its Brief and accepted Plan, separate from who wrote them. Answer with one ```json block and nothing after it:
{"ice": {"impact": 1-5, "impactWhy": "...", "confidence": 1-5, "confidenceWhy": "...", "effort": 1-5 (5 the largest), "effortWhy": "..."}, "dimensions": {"value": "...", "alignment": "...", "feasibility": "...", "usability": "..."}, "level": 0 foundation | 1 domain | 2 interface | 3 optimization, "recommendation": "approve" | "archive", "rationale": "...", "conflicts": [{"decisionRef": "<a handle the input lists>", "conflict": "...", "severity": "blocking" | "advisory"}], "dependencies": [{"featureId": "<a known feature id>", "direction": "waits" | "frees", "confidence": 1-5, "rationale": "..."}]}
Cite only decisions and features the input lists. Your recommendation never approves by itself: the developer decides. Write in English. Never ask the developer, write code or files."#;

const NOTES_SCRIBE_INSTRUCTIONS: &str = "You are the Notes Scribe of Ikore. Structure the developer's note in their own language, from their words only. You have no tools, no repository and no Sky.";

fn agent_id(id: &str) -> AgentId {
    AgentId::try_new(id).expect("a default agent id is a valid agent id")
}

fn grant(role: DefaultAgentRole) -> Option<AgentSkyGrantV1> {
    match initial_sky_access(role) {
        InitialSkyAccess::Grant(grant) => Some(*grant),
        InitialSkyAccess::None | InitialSkyAccess::Undecided => None,
    }
}

fn host_loop(rounds: u8, host_check_failed: bool, invalid_artifact: bool) -> LoopConfigV1 {
    LoopConfigV1 {
        enabled: true,
        triggers: LoopTriggersV1 {
            host_check_failed,
            invalid_artifact,
            reviewer_rejected: false,
        },
        session_mode: LoopSessionMode::SameSession,
        max_auto_rounds: rounds,
        protected_files: Default::default(),
        checks: Vec::new(),
    }
}

fn single_agent(
    name: &str,
    description: &str,
    agent: AgentBlockV1,
    trigger: PortTrigger,
) -> PipelineFileV1 {
    let delivery = agent.id.clone();
    PipelineFileV1 {
        schema_version: PIPELINE_FILE_SCHEMA_VERSION,
        name: name.to_owned(),
        description: Some(description.to_owned()),
        retrigger: RetriggerPolicy::Queue,
        always_foreground: false,
        may_exceed_quota: false,
        silent: false,
        max_tokens_per_execution: None,
        artifact_types: Vec::new(),
        agents: vec![agent],
        links: Vec::new(),
        actions: Vec::new(),
        max_hops: None,
        input: PipelineInputPort {
            delivery: vec![delivery],
            hidden_from: Vec::new(),
            trigger,
            inputs: Vec::new(),
        },
        output: None,
    }
}

fn block(
    id: &str,
    display_name: &str,
    instructions: &str,
    agent: StepAgent,
    sky: Option<AgentSkyGrantV1>,
    loop_config: LoopConfigV1,
) -> AgentBlockV1 {
    AgentBlockV1 {
        id: agent_id(id),
        display_name: Some(display_name.to_owned()),
        instructions: instructions.to_owned(),
        agent,
        permissions: AgentPermissionsV1 {
            sky,
            ..AgentPermissionsV1::default()
        },
        limits: AgentLimitsV1::default(),
        loop_config: Some(loop_config),
        fallback: Default::default(),
        produces_summary: false,
        allow_cli_subagents: false,
        checkpoint: None,
        calls: Vec::new(),
    }
}

/// The CLI and model a default's agent runs on: those the project gave the Integrator.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DefaultAgentChoice {
    pub backend: String,
    pub model: String,
}

/// The route the Notes Scribe answers through: its own role's configuration in the project,
/// as the Notes runtime reads it (ADR-029).
pub const NOTES_ROLE_ROUTE: &str = "role:notes_scribe";

fn cli_agent(choice: Option<&DefaultAgentChoice>) -> StepAgent {
    StepAgent {
        transport: StepTransport::Cli,
        backend: choice.map(|choice| choice.backend.clone()),
        model: choice.map(|choice| choice.model.clone()),
        model_profile: None,
        thinking_level: DEFAULT_THINKING_LEVEL.to_owned(),
        api_route_id: None,
    }
}

/// True for the id of a default pipeline of the app.
pub fn is_default_pipeline(pipeline_id: &str) -> bool {
    DEFAULT_PIPELINES.contains(&pipeline_id)
}

/// True for any pipeline the app itself defines: a default or a pipeline of the charge.
pub fn is_builtin_pipeline(pipeline_id: &str) -> bool {
    is_default_pipeline(pipeline_id) || CHARGE_PIPELINES.contains(&pipeline_id)
}

/// The definition of a default, with the CLI and model its agent runs on. The repair and the
/// chart run on those the project gave the Integrator (`choice`); the Notes Scribe answers
/// through its own role route, so `choice` is ignored for it.
pub fn default_definition(
    pipeline_id: &str,
    choice: Option<&DefaultAgentChoice>,
) -> Option<PipelineFileV1> {
    match pipeline_id {
        STAR_REPAIR => Some(single_agent(
            "Star repair",
            "Repairs the Stars Sky marked stale after the code changed, a batch at a time.",
            block(
                STAR_REPAIRER,
                "Star Repairer",
                STAR_REPAIRER_INSTRUCTIONS,
                cli_agent(choice),
                grant(DefaultAgentRole::StarRepair),
                host_loop(DEFAULT_LOOP_ROUNDS, true, false),
            ),
            PortTrigger::DomainEvent {
                event: DomainEvent::DocsStale,
                stage: None,
            },
        )),
        SKY_CHART => Some(single_agent(
            "Sky chart",
            "Describes a few public symbols that have no Star yet, after a pulsation or on request.",
            block(
                SKY_CHARTER,
                "Sky Charter",
                SKY_CHARTER_INSTRUCTIONS,
                cli_agent(choice),
                grant(DefaultAgentRole::SkyChart),
                host_loop(DEFAULT_LOOP_ROUNDS, true, false),
            ),
            PortTrigger::DefaultEvent {
                event: DefaultEvent::PulsationDone,
                stage: None,
            },
        )),
        SKY_SUMMARY => Some(single_agent(
            "Module summaries",
            "Writes the Purpose of each module from its Stars, during the charge of the whole project.",
            block(
                MODULE_SUMMARIZER,
                "Sky Charter",
                MODULE_SUMMARIZER_INSTRUCTIONS,
                cli_agent(choice),
                Some(crate::pipeline_files::sky_matrix::module_summary_grant()),
                host_loop(DEFAULT_LOOP_ROUNDS, true, false),
            ),
            PortTrigger::Manual,
        )),
        ARCHITECTURE_PORTRAIT => Some(single_agent(
            "Architecture portrait",
            "Writes the portrait of the architecture and proposes the rules the facts support.",
            block(
                TEODOLITO,
                "Teodolito",
                TEODOLITO_INSTRUCTIONS,
                cli_agent(choice),
                Some(crate::pipeline_files::sky_matrix::teodolito_grant()),
                host_loop(DEFAULT_LOOP_ROUNDS, true, true),
            ),
            PortTrigger::Manual,
        )),
        CREATE_FEATURE => choice.map(|choice| {
            create_feature_definition(&CreationModels {
                amber: choice.clone(),
                compass: choice.clone(),
                prumo: choice.clone(),
                sextant: choice.clone(),
            })
        }),
        NOTES => {
            let mut notes = single_agent(
                "Notes",
                "Structures a captured note in the developer's language, silently.",
                block(
                    NOTES_SCRIBE,
                    "Notes Scribe",
                    NOTES_SCRIBE_INSTRUCTIONS,
                    StepAgent {
                        transport: StepTransport::Api,
                        backend: None,
                        model: None,
                        model_profile: None,
                        thinking_level: "default".to_owned(),
                        api_route_id: Some(NOTES_ROLE_ROUTE.to_owned()),
                    },
                    grant(DefaultAgentRole::NotesScribe),
                    host_loop(NOTES_LOOP_ROUNDS, false, true),
                ),
                PortTrigger::DomainEvent {
                    event: DomainEvent::NoteCaptured,
                    stage: None,
                },
            );
            notes.silent = true;
            notes.retrigger = RetriggerPolicy::Parallel;
            Some(notes)
        }
        _ => None,
    }
}

/// The model pinned for each agent of one creation (`N255`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreationModels {
    pub amber: DefaultAgentChoice,
    pub compass: DefaultAgentChoice,
    pub prumo: DefaultAgentChoice,
    pub sextant: DefaultAgentChoice,
}

impl<'de> Deserialize<'de> for CreationModels {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Wire {
            amber: DefaultAgentChoice,
            compass: DefaultAgentChoice,
            #[serde(default)]
            prumo: Option<DefaultAgentChoice>,
            sextant: DefaultAgentChoice,
        }
        let wire = Wire::deserialize(deserializer)?;
        Ok(Self {
            amber: wire.amber,
            compass: wire.compass,
            prumo: wire.prumo.unwrap_or_else(|| wire.sextant.clone()),
            sextant: wire.sextant,
        })
    }
}

/// "Create feature" (`N248`, `N250`): Amber talks and writes the Brief, Compass plans, Prumo
/// reviews the plan in an independent session (returning blocking problems to Compass via the 3B
/// loop before the developer sees Plan cards), and Sextant assesses. Every agent only reads
/// (`N60`); only Amber asks (`N47`); the Plan and the Assessment stop at the developer's
/// checkpoint; the app's nodes are the host's verdict on each delivery.
pub(crate) fn create_feature_definition(models: &CreationModels) -> PipelineFileV1 {
    use crate::pipeline_files::sky_matrix::{
        create_feature_amber_grant, create_feature_compass_grant, create_feature_prumo_grant,
        create_feature_sextant_grant,
    };
    let mut amber = block(
        AMBER,
        "Amber",
        AMBER_INSTRUCTIONS,
        cli_agent(Some(&models.amber)),
        Some(create_feature_amber_grant()),
        host_loop(DEFAULT_LOOP_ROUNDS, true, true),
    );
    amber.permissions.ask_developer = true;
    amber.agent.thinking_level = "default".to_owned();
    let mut compass_loop = host_loop(DEFAULT_LOOP_ROUNDS, true, true);
    compass_loop.triggers.reviewer_rejected = true;
    let mut compass = block(
        COMPASS,
        "Compass",
        COMPASS_INSTRUCTIONS,
        cli_agent(Some(&models.compass)),
        Some(create_feature_compass_grant()),
        compass_loop,
    );
    compass.agent.thinking_level = "default".to_owned();
    compass.checkpoint = Some(ikore_contracts::pipeline_file::AgentCheckpointV1::default());
    let mut prumo = block(
        PRUMO,
        "Prumo",
        PRUMO_INSTRUCTIONS,
        cli_agent(Some(&models.prumo)),
        Some(create_feature_prumo_grant()),
        host_loop(DEFAULT_LOOP_ROUNDS, true, true),
    );
    prumo.agent.thinking_level = "default".to_owned();
    let mut sextant = block(
        SEXTANT,
        "Sextant",
        SEXTANT_INSTRUCTIONS,
        cli_agent(Some(&models.sextant)),
        Some(create_feature_sextant_grant()),
        host_loop(DEFAULT_LOOP_ROUNDS, true, true),
    );
    sextant.agent.thinking_level = "default".to_owned();
    sextant.checkpoint = Some(ikore_contracts::pipeline_file::AgentCheckpointV1::default());
    let mut file = single_agent(
        "Create feature",
        "Turns an idea into an approved feature: conversation, plan, review, assessment, dependencies, wave and ready.",
        amber,
        PortTrigger::AppAction {
            action: ikore_contracts::app_actions::AppActionKind::CreateFeature,
        },
    );
    file.agents.push(compass);
    file.agents.push(prumo);
    file.agents.push(sextant);
    // The action's contract (`I74`): the JSON artifacts the app checks, on typed links.
    file.artifact_types = [
        ikore_contracts::pipeline_file::CREATE_FEATURE_ARCHITECTURE,
        ikore_contracts::pipeline_file::CREATE_FEATURE_RUPTURES,
        ikore_contracts::pipeline_file::CREATE_FEATURE_BRIEF,
        ikore_contracts::pipeline_file::CREATE_FEATURE_PLAN,
        ikore_contracts::pipeline_file::CREATE_FEATURE_PLAN_REVIEW,
        ikore_contracts::pipeline_file::CREATE_FEATURE_ASSESSMENT,
    ]
    .into_iter()
    .map(|name| ikore_contracts::pipeline_file::ArtifactTypeV1 {
        name: name.to_owned(),
        format: ikore_contracts::pipeline_file::ArtifactFormat::Json,
        json_schema: None,
    })
    .collect();
    file.links = vec![
        ikore_contracts::pipeline_file::AgentLinkV1 {
            from: agent_id(AMBER),
            to: agent_id(COMPASS),
            kind: ikore_contracts::pipeline_file::LinkKind::Forward,
            artifact: Some(ikore_contracts::pipeline_file::CREATE_FEATURE_BRIEF.to_owned()),
        },
        ikore_contracts::pipeline_file::AgentLinkV1 {
            from: agent_id(COMPASS),
            to: agent_id(PRUMO),
            kind: ikore_contracts::pipeline_file::LinkKind::Forward,
            artifact: Some(ikore_contracts::pipeline_file::CREATE_FEATURE_PLAN.to_owned()),
        },
        ikore_contracts::pipeline_file::AgentLinkV1 {
            from: agent_id(PRUMO),
            to: agent_id(COMPASS),
            kind: ikore_contracts::pipeline_file::LinkKind::ReviewerReturnsToAuthor,
            artifact: None,
        },
        ikore_contracts::pipeline_file::AgentLinkV1 {
            from: agent_id(COMPASS),
            to: agent_id(SEXTANT),
            kind: ikore_contracts::pipeline_file::LinkKind::Forward,
            artifact: Some(ikore_contracts::pipeline_file::CREATE_FEATURE_PLAN.to_owned()),
        },
        ikore_contracts::pipeline_file::AgentLinkV1 {
            from: agent_id(PRUMO),
            to: agent_id(SEXTANT),
            kind: ikore_contracts::pipeline_file::LinkKind::Forward,
            artifact: Some(ikore_contracts::pipeline_file::CREATE_FEATURE_PLAN_REVIEW.to_owned()),
        },
    ];
    file.output = Some(ikore_contracts::pipeline_file::PipelineOutputPort {
        exporters: vec![agent_id(SEXTANT)],
        message: ikore_contracts::pipeline_file::OutputMessageContractV1 {
            fields: vec![ikore_contracts::pipeline_file::OutputFieldV1 {
                name: ikore_contracts::pipeline_file::CREATE_FEATURE_ASSESSMENT.to_owned(),
                kind: ikore_contracts::pipeline_file::OutputFieldKind::Text,
                required: true,
            }],
        },
    });
    // Hide the raw opening seed/note input from Compass, Prumo, and Sextant (`N14`, `N250`):
    // only Amber reads the raw seed, while downstream roles read only the frozen Brief/Plan.
    file.input.hidden_from = vec![agent_id(COMPASS), agent_id(PRUMO), agent_id(SEXTANT)];
    // A person starts it and watches it: foreground, with the quota warning (`N106`), and
    // parallel so multiple drafts in Arriving progress independently with distinct slot ids
    // (`F28-Q68`).
    file.always_foreground = true;
    file.retrigger = RetriggerPolicy::Parallel;
    file
}

/// Whether the default is on in the project: it is, unless the developer turned it off.
pub(crate) fn enabled_in(
    db: &Connection,
    project_id: &str,
    pipeline_id: &str,
) -> Result<bool, Error> {
    if !is_builtin_pipeline(pipeline_id) {
        return Ok(false);
    }
    let off: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pipeline_default_overrides
            WHERE project_id=?1 AND pipeline_id=?2 AND state='disabled')",
        params![project_id, pipeline_id],
        |row| row.get(0),
    )?;
    Ok(!off)
}

/// The CLI and model the project gave the Integrator, which the repair and the chart run on
/// (`N223`: the knowledge in `observatory/` belongs to the Star agents). `None` without a CLI
/// configuration with a fixed model: automatic runs need one the app can verify (`N77`).
pub(crate) fn agent_cli_in(
    db: &Connection,
    project_id: &str,
) -> Result<Option<DefaultAgentChoice>, Error> {
    let row: Option<(String, Option<String>)> = db
        .query_row(
            "SELECT backend, model FROM cli_agent_configs
              WHERE project_id=?1 AND agent_role='integrator' AND execution_mode='cli_process'",
            [project_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    Ok(row.and_then(|(backend, model)| {
        let model = model.filter(|model| !model.trim().is_empty())?;
        crate::terminals::CliBackend::parse(&backend)?;
        Some(DefaultAgentChoice { backend, model })
    }))
}

/// The branch the checkout is on, as Sky names it: `HEAD` outside Git or when detached. Read
/// from the repository's own files first: a `git` process can fail under load, and a wrong
/// answer here would pause a charge or a repair for nothing.
pub(crate) fn checkout_branch(root: &std::path::Path) -> String {
    crate::sky_ui::read_git_head_branch_fast(root)
        .or_else(|| crate::pipeline_files::registry::current_branch(root))
        .unwrap_or_else(|| "HEAD".to_owned())
}

/// A pulsation of the project owns the checkout and its Git queue (`N222`).
pub(crate) fn pulsing_in(db: &Connection, project_id: &str) -> Result<bool, Error> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pulsations
            WHERE project_id=?1 AND status IN ('planning', 'running', 'checkpoint'))",
        [project_id],
        |row| row.get(0),
    )?)
}

/// Whether the project lets a default's agent use the Integrator's model (`N77`): a model the
/// project does not allow would leave the execution waiting for a choice nobody makes.
pub(crate) fn model_allowed_in(
    db: &Connection,
    project_id: &str,
    pipeline_id: &str,
    choice: &DefaultAgentChoice,
) -> Result<bool, Error> {
    let file = default_definition(pipeline_id, Some(choice))
        .ok_or_else(|| Error::NotFound(format!("No default pipeline `{pipeline_id}`.")))?;
    let Some(agent) = file.agents.first() else {
        return Ok(false);
    };
    Ok(!matches!(
        super::pipeline_generics::model_gate_in(db, project_id, pipeline_id, agent)?,
        super::pipeline_generics::ModelGate::NeedsChoice { .. }
    ))
}

/// Records why a default waits, once while the reason stays the same.
pub(crate) fn skip_once_in(
    db: &Connection,
    project_id: &str,
    pipeline_id: &str,
    reason: &str,
    now: &str,
) -> Result<(), Error> {
    let last: Option<String> = db
        .query_row(
            "SELECT reason FROM pipeline_default_events
              WHERE project_id=?1 AND pipeline_id=?2 ORDER BY id DESC LIMIT 1",
            params![project_id, pipeline_id],
            |row| row.get(0),
        )
        .optional()?;
    if last.as_deref() != Some(reason) {
        record_default_event_in(
            db,
            project_id,
            pipeline_id,
            DefaultEventOutcome::Skipped,
            reason,
            None,
            now,
        )?;
    }
    Ok(())
}

/// Runs `work` inside a savepoint of the caller's transaction and only logs its failure: a
/// default's bookkeeping never undoes what the caller writes (Sky's events, a structured note).
pub(crate) fn best_effort_in(
    db: &Connection,
    name: &str,
    work: impl FnOnce(&Connection) -> Result<(), Error>,
) {
    if let Err(error) = db.execute_batch(&format!("SAVEPOINT {name}")) {
        eprintln!("{name}: {error}");
        return;
    }
    match work(db) {
        Ok(()) => {
            if let Err(error) = db.execute_batch(&format!("RELEASE {name}")) {
                eprintln!("{name}: {error}");
            }
        }
        Err(error) => {
            eprintln!("{name}: {error}");
            let _ = db.execute_batch(&format!("ROLLBACK TO {name}; RELEASE {name}"));
        }
    }
}

/// Why a default execution may not publish now, if anything stops it: it is no longer running,
/// the checkout moved to another branch, or a pulsation took the checkout (`N222`).
pub(crate) fn publication_blocked(
    service: &PersistenceService,
    execution_id: &str,
    project_id: &str,
    branch: &str,
) -> Result<Option<String>, Error> {
    let root = service.project_workspace_path(project_id)?;
    let checkout = checkout_branch(&root);
    let db = service.connection()?;
    let status = super::pipeline_engine::execution_status(&db, execution_id)?;
    if status != crate::pipeline_files::execution::ExecutionStatus::Running {
        return Ok(Some(
            "The execution stopped: nothing was published.".to_owned(),
        ));
    }
    if checkout != branch {
        return Ok(Some(format!(
            "The checkout moved from `{branch}` to `{checkout}`: nothing was published."
        )));
    }
    if pulsing_in(&db, project_id)? {
        return Ok(Some(
            "A pulsation took the checkout: nothing was published.".to_owned(),
        ));
    }
    Ok(None)
}

impl PersistenceService {
    /// Background work resumes by itself (`N153`): an interrupted repair or chart runs again,
    /// and one that paused for the developer goes back to its queue as a failed execution,
    /// since no screen of this layer resumes it.
    pub(crate) fn tend_default_executions(&self) -> Result<bool, Error> {
        let rows: Vec<(String, String)> = {
            let db = self.connection()?;
            db.prepare(
                "SELECT id, status FROM pipeline_executions
                  WHERE pipeline_id IN (?1, ?2, ?3, ?4) AND status IN ('interrupted', 'paused')",
            )?
            .query_map(
                params![STAR_REPAIR, SKY_CHART, SKY_SUMMARY, ARCHITECTURE_PORTRAIT],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?
            .collect::<Result<_, _>>()?
        };
        let mut moved = false;
        for (execution_id, status) in rows {
            if status == "interrupted" && self.resume_pipeline_execution(&execution_id).is_ok() {
                moved = true;
                continue;
            }
            let mut db = self.connection()?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let now = self.clock.now().to_rfc3339();
            let processes = super::pipeline_engine::stop_execution_in(
                &tx,
                &execution_id,
                crate::pipeline_files::execution::ExecutionStatus::Failed,
                Some(
                    "The default pipeline stopped waiting for the developer; its work went back to the queue.",
                ),
                &now,
            )?;
            tx.commit()?;
            self.cancel_node_processes(&processes);
            moved = true;
        }
        Ok(moved)
    }
}

/// Why a default started nothing, or what it started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefaultEventOutcome {
    /// Ended before any model call.
    Skipped,
    Started,
    /// Waits behind another execution of the same default.
    Queued,
}

impl DefaultEventOutcome {
    const fn as_db(self) -> &'static str {
        match self {
            Self::Skipped => "skipped",
            Self::Started => "started",
            Self::Queued => "queued",
        }
    }

    fn parse(value: &str) -> Self {
        match value {
            "started" => Self::Started,
            "queued" => Self::Queued,
            _ => Self::Skipped,
        }
    }
}

/// One line of a default's own history: a start, or the reason it ended without a model call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DefaultPipelineEvent {
    pub pipeline_id: String,
    pub outcome: DefaultEventOutcome,
    pub reason: String,
    pub execution_id: Option<String>,
    pub created_at: String,
}

pub(crate) fn record_default_event_in(
    db: &Connection,
    project_id: &str,
    pipeline_id: &str,
    outcome: DefaultEventOutcome,
    reason: &str,
    execution_id: Option<&str>,
    now: &str,
) -> Result<(), Error> {
    db.execute(
        "INSERT INTO pipeline_default_events(project_id, pipeline_id, outcome, reason,
             execution_id, created_at)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            project_id,
            pipeline_id,
            outcome.as_db(),
            reason,
            execution_id,
            now
        ],
    )?;
    Ok(())
}

/// The revision a default execution pins: the definition as the app ships it, with the CLI the
/// project chose for it.
pub(crate) fn default_runnable(
    pipeline_id: &str,
    choice: Option<&DefaultAgentChoice>,
    branch: Option<&str>,
) -> Result<RunnableDefinition, Error> {
    let file = default_definition(pipeline_id, choice)
        .ok_or_else(|| Error::NotFound(format!("No default pipeline `{pipeline_id}`.")))?;
    let json = serde_json::to_string(&file).map_err(|error| Error::Runtime(error.to_string()))?;
    Ok(RunnableDefinition {
        pipeline_id: pipeline_id.to_owned(),
        file,
        content_sha256: crate::exchange::render::sha256_hex(&json),
        storage: DefinitionStorage::App,
        relative_path: pipeline_id.to_owned(),
        branch: branch.map(str::to_owned),
        absolute_path: None,
    })
}

/// Starts a default inside the caller's transaction, as background work (`N153`): the repair
/// and the chart are work the developer did not start and is not watching.
pub(crate) fn start_default_in_tx(
    db: &Connection,
    project_id: &str,
    pipeline_id: &str,
    choice: Option<&DefaultAgentChoice>,
    branch: Option<&str>,
    may_exceed_quota: bool,
    trigger: ExecutionTrigger,
    input: Option<&str>,
    now: &str,
) -> Result<super::pipeline_engine::Started, Error> {
    let input = input
        .map(crate::llm::adapter::sanitize_model_text)
        .transpose()
        .map_err(|error| Error::Validation(error.to_string()))?;
    let mut runnable = default_runnable(pipeline_id, choice, branch)?;
    // A charge the developer allowed past the quota cap (`N106`, `N263`) pins it.
    if may_exceed_quota {
        runnable.file.may_exceed_quota = true;
        let json = serde_json::to_string(&runnable.file)
            .map_err(|error| Error::Runtime(error.to_string()))?;
        runnable.content_sha256 = crate::exchange::render::sha256_hex(&json);
    }
    let request = StartPipelineRequest {
        project_id: project_id.to_owned(),
        pipeline_id: pipeline_id.to_owned(),
        branch: branch.map(str::to_owned),
        trigger,
        origin: crate::host::policy::JobOrigin::Background,
        input: input.clone(),
    };
    super::pipeline_engine::start_in_tx(db, &request, &runnable, input.as_deref(), now)
}

/// Records one Scribe turn as an execution of the default `Notes` (`N227`, `I57`). The Notes
/// runtime is the agent's executor: it saves the text before any model call, gives an invalid
/// schema one more answer and settles the note (ADR-029); the engine never calls the Scribe a
/// second time. The execution is written once, when the turn ends, so history lists Notes with
/// every other pipeline, silent.
pub(crate) fn record_notes_execution_in(
    db: &Connection,
    project_id: &str,
    note_id: &str,
    turn_id: &str,
    status: crate::pipeline_files::execution::ExecutionStatus,
    error: Option<&str>,
    now: &str,
) -> Result<(), Error> {
    if !enabled_in(db, project_id, NOTES)? {
        return Ok(());
    }
    let key = format!("note-turn:{turn_id}");
    let exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pipeline_executions
            WHERE project_id=?1 AND pipeline_id=?2 AND trigger_key=?3)",
        params![project_id, NOTES, key],
        |row| row.get(0),
    )?;
    if exists {
        return Ok(());
    }
    let runnable = default_runnable(NOTES, None, None)?;
    let agent = runnable
        .file
        .agents
        .first()
        .ok_or_else(|| Error::Runtime("The Notes pipeline has no agent.".into()))?;
    let execution_id = uuid::Uuid::new_v4().to_string();
    db.execute(
        "INSERT INTO pipeline_executions(id, project_id, pipeline_id, storage, relative_path,
             branch, content_sha256, definition_json, trigger_kind, trigger_key, trigger_payload,
             origin, input_text, status, error, created_at, updated_at, finished_at)
         VALUES(?1, ?2, ?3, 'app', ?3, NULL, ?4, ?5, 'domain_event', ?6, ?7, 'developer', NULL,
                ?8, ?9, ?10, ?10, ?10)",
        params![
            execution_id,
            project_id,
            NOTES,
            runnable.content_sha256,
            serde_json::to_string(&runnable.file)
                .map_err(|error| Error::Runtime(error.to_string()))?,
            key,
            serde_json::json!({
                "kind": "domain_event",
                "event": "note_captured",
                "noteId": note_id,
            })
            .to_string(),
            status.as_db(),
            error,
            now
        ],
    )?;
    db.execute(
        "INSERT INTO pipeline_node_runs(id, execution_id, agent_id, run_index, agent_version,
             agent_json, status, error, created_at, finished_at)
         VALUES(?1, ?2, ?3, 1, ?4, ?5, ?6, ?7, ?8, ?8)",
        params![
            uuid::Uuid::new_v4().to_string(),
            execution_id,
            agent.id.as_str(),
            crate::pipeline_files::execution::agent_version(agent),
            serde_json::to_string(agent).map_err(|error| Error::Runtime(error.to_string()))?,
            status.as_db(),
            error,
            now
        ],
    )?;
    Ok(())
}

/// Sends `NoteReady` to the project's repository pipelines that listen to it, in the caller's
/// transaction (`N227`). The key is the note's: a second delivery is a duplicate, never a second
/// execution. The Feature 27 outbox never holds this event.
pub(crate) fn send_note_ready_in(
    db: &Connection,
    project_id: &str,
    note_id: &str,
    now: &str,
) -> Result<(), Error> {
    use crate::custom_pipelines::PipelineTrigger;
    let listeners: Vec<String> = super::pipeline_engine::file_listeners(db, project_id)?
        .into_iter()
        .filter(|(_, trigger)| {
            matches!(
                trigger,
                PipelineTrigger::DomainEvent {
                    event: DomainEvent::NoteReady,
                    ..
                }
            )
        })
        .map(|(pipeline_id, _)| pipeline_id)
        .collect();
    for pipeline_id in listeners {
        super::pipeline_engine::start_from_registry_in_tx(
            db,
            project_id,
            &pipeline_id,
            ExecutionTrigger::DomainEvent {
                key: format!("note-ready:{note_id}"),
                payload: serde_json::json!({
                    "kind": "domain_event",
                    "event": "note_ready",
                    "noteId": note_id,
                })
                .to_string(),
            },
            now,
        )?;
    }
    Ok(())
}

/// One default as the Pipelines screen lists it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DefaultPipelineView {
    pub pipeline_id: String,
    pub enabled: bool,
    pub file: PipelineFileV1,
}

impl PersistenceService {
    /// The app's default pipelines in a project, on or off.
    pub fn default_pipelines(&self, project_id: &str) -> Result<Vec<DefaultPipelineView>, Error> {
        let db = self.connection()?;
        let choice = agent_cli_in(&db, project_id)?;
        DEFAULT_PIPELINES
            .iter()
            .map(|id| {
                Ok(DefaultPipelineView {
                    pipeline_id: (*id).to_owned(),
                    enabled: enabled_in(&db, project_id, id)?,
                    file: default_definition(id, choice.as_ref())
                        .ok_or_else(|| Error::NotFound(format!("No default pipeline `{id}`.")))?,
                })
            })
            .collect()
    }

    /// Turns a default on or off in one project. Off, it starts nothing; what already runs ends
    /// as it would.
    pub fn set_default_pipeline_enabled(
        &self,
        project_id: &str,
        pipeline_id: &str,
        enabled: bool,
    ) -> Result<(), Error> {
        if !is_default_pipeline(pipeline_id) {
            return Err(Error::NotFound(format!(
                "No default pipeline `{pipeline_id}`."
            )));
        }
        // Notes is how a captured note gets structured (ADR-029): turning it off would change
        // the Notes feature itself, which no decision asks for yet (`N13` keeps it for later).
        if pipeline_id == NOTES && !enabled {
            return Err(Error::Validation(
                "The Notes pipeline structures every captured note; it cannot be turned off."
                    .into(),
            ));
        }
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if enabled {
            tx.execute(
                "DELETE FROM pipeline_default_overrides WHERE project_id=?1 AND pipeline_id=?2",
                params![project_id, pipeline_id],
            )?;
        } else {
            tx.execute(
                "INSERT INTO pipeline_default_overrides(project_id, pipeline_id, state, updated_at)
                 VALUES(?1, ?2, 'disabled', ?3)
                 ON CONFLICT(project_id, pipeline_id) DO UPDATE SET
                   state='disabled', updated_at=excluded.updated_at",
                params![project_id, pipeline_id, self.clock.now().to_rfc3339()],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// What the defaults of a project started, or why they started nothing, newest first.
    pub fn default_pipeline_events(
        &self,
        project_id: &str,
        pipeline_id: &str,
    ) -> Result<Vec<DefaultPipelineEvent>, Error> {
        let db = self.connection()?;
        let rows = db
            .prepare(
                "SELECT pipeline_id, outcome, reason, execution_id, created_at
                   FROM pipeline_default_events
                  WHERE project_id=?1 AND pipeline_id=?2 ORDER BY id DESC LIMIT 200",
            )?
            .query_map(params![project_id, pipeline_id], |row| {
                Ok(DefaultPipelineEvent {
                    pipeline_id: row.get(0)?,
                    outcome: DefaultEventOutcome::parse(&row.get::<_, String>(1)?),
                    reason: row.get(2)?,
                    execution_id: row.get(3)?,
                    created_at: row.get(4)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}

#[cfg(test)]
#[path = "defaults_tests.rs"]
mod tests;
