//! The initial Sky matrix of the default agents and the ports of the `Implementação` pipeline
//! (`N3`, `N71`, `N226`, `N231`; `I60`).
//!
//! Each default role gets the searches, the reads and the writes in Sky that `N231` gives it,
//! and its starting number of queries (`N226`): 3 for the pulsation's agents, 6 for those that
//! consolidate or investigate, 3 for `sky-chart`. The default pipelines start from these grants
//! and the developer may edit them in their copy (`N56`). The balance belongs to the agent's
//! step: every round of its return loop spends from the same one (`N213`, `N217`); the engine
//! keys the Sky budget by execution and agent, never by run. The Companion's 5 queries per
//! message stay its own policy (`ST-R09`).

use ikore_contracts::app_actions::AppActionKind;
use ikore_contracts::custom_pipeline::{
    AgentSkyGrantV1, AgentSkyRole, AgentSkySearchType, AgentSkyStageProfileV1, AgentSkyStarKind,
    AgentSkyStructureOp, AgentSkyStructureType, DEFAULT_SKY_PROPOSAL_LIMIT, DefaultEvent,
    DomainEvent,
};
use ikore_contracts::identity::AgentId;
use ikore_contracts::pipeline_file::{
    OutputFieldKind, OutputFieldV1, OutputMessageContractV1, PipelineInputPort, PipelineOutputPort,
    PortTrigger,
};

/// Starting queries of an agent of the pulsation (`N226`).
pub const PULSATION_SKY_QUERIES: i64 = 3;
/// Starting queries of an agent that consolidates or investigates (`N226`).
pub const CONSOLIDATOR_SKY_QUERIES: i64 = 6;
/// Starting queries of `sky-chart`, the brownfield chart (`N226`).
pub const SKY_CHART_QUERIES: i64 = 3;

/// A default agent of Ikore, by the role its Sky access follows (`N231`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DefaultAgentRole {
    Intake,
    /// The Specification stage, and the two agents it becomes (`N58`).
    Specification,
    RequirementsBinder,
    AnchorPlanner,
    Contract,
    Code,
    Test,
    Integrator,
    StarProposer,
    StarRepair,
    SkyChart,
    Learning,
    NotesScribe,
    Visualizer,
    /// Waits for the Forge's current design (`N231`).
    FeatureAgent,
}

impl DefaultAgentRole {
    pub const ALL: [Self; 15] = [
        Self::Intake,
        Self::Specification,
        Self::RequirementsBinder,
        Self::AnchorPlanner,
        Self::Contract,
        Self::Code,
        Self::Test,
        Self::Integrator,
        Self::StarProposer,
        Self::StarRepair,
        Self::SkyChart,
        Self::Learning,
        Self::NotesScribe,
        Self::Visualizer,
        Self::FeatureAgent,
    ];
}

/// What a default agent may do in Sky at first (`N231`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InitialSkyAccess {
    /// No Sky at all.
    None,
    /// Not decided yet; the agent starts without Sky.
    Undecided,
    Grant(Box<AgentSkyGrantV1>),
}

fn grant(searches: Vec<AgentSkySearchType>, read_star: bool, queries: i64) -> AgentSkyGrantV1 {
    AgentSkyGrantV1 {
        search_types: searches,
        read_star,
        query_limit: Some(queries),
        proposal_limit: Some(0),
        ..AgentSkyGrantV1::default()
    }
}

/// A grant that searches everything, stage searches included, with the stage profile of `role`.
fn everything(role: AgentSkyRole, queries: i64) -> AgentSkyGrantV1 {
    let mut all = grant(AgentSkySearchType::ALL.to_vec(), true, queries);
    all.stage = Some(AgentSkyStageProfileV1 {
        role: Some(role),
        kinds: AgentSkyStarKind::ALL.to_vec(),
    });
    all
}

fn proposing(mut base: AgentSkyGrantV1) -> AgentSkyGrantV1 {
    base.propose_star_kinds = AgentSkyStarKind::ALL.to_vec();
    base.proposal_limit = Some(i64::from(DEFAULT_SKY_PROPOSAL_LIMIT));
    base
}

/// The searches, reads and writes a default agent starts with (`N231`) and its starting number
/// of queries (`N226`).
pub fn initial_sky_access(role: DefaultAgentRole) -> InitialSkyAccess {
    use AgentSkySearchType as Search;
    use DefaultAgentRole as Role;
    let access = match role {
        Role::Intake => grant(
            vec![Search::Project, Search::Docs],
            false,
            PULSATION_SKY_QUERIES,
        ),
        Role::Specification | Role::RequirementsBinder | Role::AnchorPlanner => grant(
            vec![Search::Project, Search::Feature, Search::Docs, Search::Kind],
            true,
            PULSATION_SKY_QUERIES,
        ),
        Role::Contract => {
            let mut contract = grant(
                vec![Search::Feature, Search::Stage, Search::Symbol],
                true,
                PULSATION_SKY_QUERIES,
            );
            contract.stage = Some(AgentSkyStageProfileV1 {
                role: Some(AgentSkyRole::Contract),
                kinds: vec![
                    AgentSkyStarKind::Contract,
                    AgentSkyStarKind::Invariant,
                    AgentSkyStarKind::DataModel,
                    AgentSkyStarKind::Behavior,
                ],
            });
            contract
        }
        Role::Code => grant(
            vec![Search::Feature, Search::Symbol, Search::Path],
            true,
            PULSATION_SKY_QUERIES,
        ),
        Role::Test => {
            let mut test = grant(
                vec![Search::Feature, Search::Stage, Search::Kind],
                false,
                PULSATION_SKY_QUERIES,
            );
            test.stage = Some(AgentSkyStageProfileV1 {
                role: Some(AgentSkyRole::Test),
                kinds: vec![
                    AgentSkyStarKind::Test,
                    AgentSkyStarKind::Behavior,
                    AgentSkyStarKind::Invariant,
                    AgentSkyStarKind::Gotcha,
                ],
            });
            test
        }
        // The Integrator reads everything and writes nothing (`N231`).
        Role::Integrator => everything(AgentSkyRole::Integrator, CONSOLIDATOR_SKY_QUERIES),
        Role::StarProposer => {
            let mut proposer = proposing(everything(
                AgentSkyRole::Integrator,
                CONSOLIDATOR_SKY_QUERIES,
            ));
            proposer.structure_types = AgentSkyStructureType::ALL.to_vec();
            proposer
        }
        // Upserts and deletions of Stars (`N222`).
        Role::StarRepair => {
            let mut repair = proposing(everything(
                AgentSkyRole::Integrator,
                CONSOLIDATOR_SKY_QUERIES,
            ));
            repair.delete_star_kinds = AgentSkyStarKind::ALL.to_vec();
            repair
        }
        Role::Learning => everything(AgentSkyRole::Learning, CONSOLIDATOR_SKY_QUERIES),
        // The brownfield chart only ensures Constellations exist (`N231`).
        Role::SkyChart => {
            let mut chart = proposing(grant(
                vec![Search::Project, Search::Path, Search::Symbol],
                true,
                SKY_CHART_QUERIES,
            ));
            chart.structure_types = AgentSkyStructureType::ALL.to_vec();
            chart.structure_ops = vec![AgentSkyStructureOp::Ensure];
            // A batch is up to K Stars, each of which may need its own Constellation.
            chart.proposal_limit = Some(i64::from(
                2 * crate::persistence_service::sky_chart::DEFAULT_MAX_SYMBOLS,
            ));
            chart
        }
        Role::NotesScribe | Role::Visualizer => return InitialSkyAccess::None,
        Role::FeatureAgent => return InitialSkyAccess::Undecided,
    };
    InitialSkyAccess::Grant(Box::new(access))
}

/// Layer 3 of a charge, the module summaries (`N261`): the Sky Charter in another role. It reads
/// Stars and writes only the `Purpose` of component Constellations, never a Star.
pub fn module_summary_grant() -> AgentSkyGrantV1 {
    AgentSkyGrantV1 {
        search_types: vec![AgentSkySearchType::Project, AgentSkySearchType::Path],
        read_star: true,
        structure_types: vec![AgentSkyStructureType::Component],
        structure_ops: vec![AgentSkyStructureOp::Inspect, AgentSkyStructureOp::SetProse],
        query_limit: Some(SKY_CHART_QUERIES),
        proposal_limit: Some(i64::from(DEFAULT_SKY_PROPOSAL_LIMIT)),
        ..AgentSkyGrantV1::default()
    }
}

/// The Teodolito (`N269`): it receives the facts ready and only reads Sky; the portrait and the
/// proposals go back in its answer, and the app writes what the developer accepts.
pub fn teodolito_grant() -> AgentSkyGrantV1 {
    AgentSkyGrantV1 {
        search_types: vec![
            AgentSkySearchType::Project,
            AgentSkySearchType::Docs,
            AgentSkySearchType::Path,
        ],
        read_star: true,
        query_limit: Some(ikore_contracts::architecture::TEODOLITO_SKY_QUERIES),
        proposal_limit: Some(0),
        ..AgentSkyGrantV1::default()
    }
}

/// The Feature Agent of "Create feature" (`N253`): project, docs, kind and `read_star`, 3 queries.
pub fn create_feature_amber_grant() -> AgentSkyGrantV1 {
    AgentSkyGrantV1 {
        search_types: vec![
            AgentSkySearchType::Project,
            AgentSkySearchType::Docs,
            AgentSkySearchType::Kind,
        ],
        read_star: true,
        query_limit: Some(3),
        proposal_limit: Some(0),
        ..AgentSkyGrantV1::default()
    }
}

/// The Planner (`N253`): adds feature, symbol and path, 6 queries like the investigators.
pub fn create_feature_compass_grant() -> AgentSkyGrantV1 {
    AgentSkyGrantV1 {
        search_types: vec![
            AgentSkySearchType::Project,
            AgentSkySearchType::Feature,
            AgentSkySearchType::Docs,
            AgentSkySearchType::Kind,
            AgentSkySearchType::Symbol,
            AgentSkySearchType::Path,
        ],
        read_star: true,
        query_limit: Some(6),
        proposal_limit: Some(0),
        ..AgentSkyGrantV1::default()
    }
}

/// The independent Plan Reviewer, Prumo (`N253`, `I66`, `I76`): Compass's read-only scope with 3
/// queries shared across rounds, zero proposals.
pub fn create_feature_prumo_grant() -> AgentSkyGrantV1 {
    let mut prumo = create_feature_compass_grant();
    prumo.query_limit = Some(3);
    prumo
}

/// The Assessor (`N253`): project, feature, docs, kind and `read_star`, 3 queries.
pub fn create_feature_sextant_grant() -> AgentSkyGrantV1 {
    AgentSkyGrantV1 {
        search_types: vec![
            AgentSkySearchType::Project,
            AgentSkySearchType::Feature,
            AgentSkySearchType::Docs,
            AgentSkySearchType::Kind,
        ],
        read_star: true,
        query_limit: Some(3),
        proposal_limit: Some(0),
        ..AgentSkyGrantV1::default()
    }
}

/// What the app itself writes for the portrait: the `hub` and the accepted `decision`
/// Constellations with their Stars (`N268`, `N273`). No agent holds this grant.
pub(crate) fn portrait_host_grant() -> AgentSkyGrantV1 {
    AgentSkyGrantV1 {
        search_types: Vec::new(),
        read_star: true,
        propose_star_kinds: vec![AgentSkyStarKind::Decision],
        structure_types: vec![AgentSkyStructureType::Hub, AgentSkyStructureType::Decision],
        structure_ops: vec![
            AgentSkyStructureOp::Ensure,
            AgentSkyStructureOp::Inspect,
            AgentSkyStructureOp::SetProse,
        ],
        // One inspect per section rewritten: the hub's two, a decision's three.
        query_limit: Some(8),
        proposal_limit: Some(64),
        ..AgentSkyGrantV1::default()
    }
}

/// The ports of the `Implementação` pipeline (`N3`, `N71`): one input, delivered to `Intake`
/// and seen by every agent; one exporter at the close, the `Integrator`.
pub fn implementation_ports() -> Option<(PipelineInputPort, PipelineOutputPort)> {
    let intake = AgentId::try_new("intake").ok()?;
    let integrator = AgentId::try_new("integrator").ok()?;
    Some((
        PipelineInputPort {
            delivery: vec![intake],
            hidden_from: Vec::new(),
            trigger: PortTrigger::AppAction {
                action: AppActionKind::Pulsation,
            },
            inputs: Vec::new(),
        },
        PipelineOutputPort {
            exporters: vec![integrator],
            message: OutputMessageContractV1 {
                fields: vec![OutputFieldV1 {
                    name: "summary".into(),
                    kind: OutputFieldKind::Text,
                    required: true,
                }],
            },
        },
    ))
}

/// The events of the `Implementação` pipeline's stages stay the host's own `emit` (`N231`):
/// no agent sends them.
pub const IMPLEMENTATION_STAGE_EVENT: DefaultEvent = DefaultEvent::StagePassed;
/// The checkpoint event of the `Implementação` pipeline, also the host's own `emit` (`N231`).
pub const IMPLEMENTATION_CHECKPOINT_EVENT: DomainEvent = DomainEvent::CheckpointReady;

#[cfg(test)]
#[path = "sky_matrix_tests.rs"]
mod tests;
