#![allow(
    clippy::unwrap_used,
    reason = "Matrix tests assert the exact grants of each default role."
)]

use ikore_contracts::custom_pipeline::AgentSkySearchType as Search;
use ikore_sky::observatory::ConstellationType;
use ikore_sky::search::HostSearchContext;
use ikore_sky::tools::SkyCapability;

use super::*;

fn granted(role: DefaultAgentRole) -> AgentSkyGrantV1 {
    match initial_sky_access(role) {
        InitialSkyAccess::Grant(grant) => *grant,
        other => panic!("{role:?}: {other:?}"),
    }
}

#[test]
fn each_default_role_starts_with_the_searches_and_writes_of_n231() {
    use DefaultAgentRole as Role;
    let searches = |role| granted(role).search_types;
    assert_eq!(searches(Role::Intake), [Search::Project, Search::Docs]);
    for role in [
        Role::Specification,
        Role::RequirementsBinder,
        Role::AnchorPlanner,
    ] {
        assert_eq!(
            searches(role),
            [Search::Project, Search::Feature, Search::Docs, Search::Kind]
        );
        assert!(granted(role).read_star);
    }
    assert_eq!(
        searches(Role::Contract),
        [Search::Feature, Search::Stage, Search::Symbol]
    );
    assert_eq!(
        searches(Role::Code),
        [Search::Feature, Search::Symbol, Search::Path]
    );
    assert_eq!(
        searches(Role::Test),
        [Search::Feature, Search::Stage, Search::Kind]
    );
    // The Integrator reads everything and proposes nothing.
    let integrator = granted(Role::Integrator);
    assert_eq!(integrator.search_types, Search::ALL);
    assert!(integrator.propose_star_kinds.is_empty() && integrator.structure_types.is_empty());
    // star-repair also deletes; the Star Proposer also shapes Constellations.
    assert!(!granted(Role::StarRepair).delete_star_kinds.is_empty());
    assert!(!granted(Role::StarProposer).structure_types.is_empty());
    // NotesScribe and the Visualizer have no Sky; the Feature Agent waits for the Forge.
    assert_eq!(
        initial_sky_access(Role::NotesScribe),
        InitialSkyAccess::None
    );
    assert_eq!(initial_sky_access(Role::Visualizer), InitialSkyAccess::None);
    assert_eq!(
        initial_sky_access(Role::FeatureAgent),
        InitialSkyAccess::Undecided
    );
    // Every grant is valid as a pipeline file would hold it.
    for role in Role::ALL {
        if let InitialSkyAccess::Grant(grant) = initial_sky_access(role) {
            let mut errors = Vec::new();
            grant.validate("agent", &mut errors);
            assert!(errors.is_empty(), "{role:?}: {errors:?}");
        }
    }
}

#[test]
fn starting_queries_are_3_for_the_pulsation_6_for_consolidators_and_3_for_the_chart() {
    use DefaultAgentRole as Role;
    let limit = |role| granted(role).query_limit.unwrap();
    for role in [
        Role::Intake,
        Role::Specification,
        Role::RequirementsBinder,
        Role::AnchorPlanner,
        Role::Contract,
        Role::Code,
        Role::Test,
    ] {
        assert_eq!(limit(role), 3, "{role:?}");
    }
    for role in [
        Role::Integrator,
        Role::StarProposer,
        Role::StarRepair,
        Role::Learning,
    ] {
        assert_eq!(limit(role), 6, "{role:?}");
    }
    assert_eq!(limit(Role::SkyChart), 3);
    // The Companion keeps 5 queries per message (`ST-R09`).
    assert_eq!(
        ikore_sky::tools::default_companion_sky_policy().query_limit_per_message,
        5
    );
}

#[test]
fn the_chart_only_ensures_constellations() {
    let context = HostSearchContext {
        project_id: "project".into(),
        branch_ref: "main".into(),
        head_oid: "head".into(),
        execution_id: "pipeline-agent:e:chart".into(),
        active_feature_constellation: None,
        required_context_paths: Vec::new(),
        active_stage_role: None,
        stage_allowed_kinds: None,
    };
    let policy = crate::sky_host::agent_policy::effective_sky_policy(
        Some(&granted(DefaultAgentRole::SkyChart)),
        &context,
    );
    assert!(
        policy
            .capabilities
            .contains(&SkyCapability::ProposeConstellationEnsure(
                ConstellationType::Component
            ))
    );
    assert!(policy.capabilities.iter().all(|capability| !matches!(
        capability,
        SkyCapability::ProposeConstellationSetProse(_)
            | SkyCapability::ProposeConstellationInspect(_)
    )));
    // A grant that names no operation keeps all three, as before.
    let proposer = crate::sky_host::agent_policy::effective_sky_policy(
        Some(&granted(DefaultAgentRole::StarProposer)),
        &context,
    );
    assert!(
        proposer
            .capabilities
            .contains(&SkyCapability::ProposeConstellationSetProse(
                ConstellationType::Component
            ))
    );
}

#[test]
fn the_implementation_takes_one_input_at_intake_and_exports_once_at_the_integrator() {
    let (input, output) = implementation_ports().unwrap();
    assert_eq!(input.delivery.len(), 1);
    assert_eq!(input.delivery[0].as_str(), "intake");
    assert!(input.hidden_from.is_empty(), "every agent sees it (`N71`)");
    assert_eq!(output.exporters.len(), 1);
    assert_eq!(output.exporters[0].as_str(), "integrator");
    assert_eq!(IMPLEMENTATION_STAGE_EVENT, DefaultEvent::StagePassed);
    assert_eq!(
        IMPLEMENTATION_CHECKPOINT_EVENT,
        DomainEvent::CheckpointReady
    );
}
