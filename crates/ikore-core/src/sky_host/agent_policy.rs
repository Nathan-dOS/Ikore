//! Converts pipeline grants to the effective Sky policy for a step (`4-Q60`, `4-Q69`).

use ikore_contracts::custom_pipeline::{
    AgentSkyGrantV1, AgentSkySearchType, AgentSkyStarKind, AgentSkyStructureOp,
    AgentSkyStructureType, DEFAULT_SKY_PROPOSAL_LIMIT, DEFAULT_SKY_QUERY_LIMIT,
};
use ikore_sky::observatory::{ConstellationType, StarKind};
use ikore_sky::search::{HostSearchContext, SearchQueryType};
use ikore_sky::tools::{ExecutorSkyPolicy, SkyCapability};

/// Resolves the validated grant against the host's active feature. An absent grant gives the
/// executor no Sky capabilities. Limits are kept within the contract even for a direct caller.
pub fn effective_sky_policy(
    grant: Option<&AgentSkyGrantV1>,
    context: &HostSearchContext,
) -> ExecutorSkyPolicy {
    let mut policy = ExecutorSkyPolicy {
        executor_id: context.execution_id.clone(),
        host_context_only: true,
        capabilities: Vec::new(),
        query_limit: DEFAULT_SKY_QUERY_LIMIT,
        proposal_limit: DEFAULT_SKY_PROPOSAL_LIMIT,
    };
    let Some(grant) = grant else { return policy };

    policy.capabilities.extend(
        grant
            .search_types
            .iter()
            .copied()
            .map(search_type)
            .filter(|kind| {
                *kind != SearchQueryType::Feature || context.active_feature_constellation.is_some()
            })
            .map(SkyCapability::Search),
    );
    if grant.read_star {
        policy.capabilities.push(SkyCapability::ReadStar);
    }
    policy.capabilities.extend(
        grant
            .propose_star_kinds
            .iter()
            .copied()
            .map(star_kind)
            .map(SkyCapability::ProposeStarsUpsert),
    );
    policy.capabilities.extend(
        grant
            .delete_star_kinds
            .iter()
            .copied()
            .map(star_kind)
            .map(SkyCapability::ProposeStarsDelete),
    );
    let allows = |op: AgentSkyStructureOp| {
        grant.structure_ops.is_empty() || grant.structure_ops.contains(&op)
    };
    for kind in grant.structure_types.iter().copied().map(structure_type) {
        if allows(AgentSkyStructureOp::Ensure) {
            policy
                .capabilities
                .push(SkyCapability::ProposeConstellationEnsure(kind));
        }
        if allows(AgentSkyStructureOp::Inspect) {
            policy
                .capabilities
                .push(SkyCapability::ProposeConstellationInspect(kind));
        }
        if allows(AgentSkyStructureOp::SetProse) {
            policy
                .capabilities
                .push(SkyCapability::ProposeConstellationSetProse(kind));
        }
    }
    if let Some(limit) = grant.query_limit {
        policy.query_limit = limit.clamp(1, 20) as u32;
    }
    if let Some(limit) = grant.proposal_limit {
        policy.proposal_limit = limit.clamp(0, 50) as u32;
    }
    policy
}

fn search_type(kind: AgentSkySearchType) -> SearchQueryType {
    match kind {
        AgentSkySearchType::Project => SearchQueryType::Project,
        AgentSkySearchType::Feature => SearchQueryType::Feature,
        AgentSkySearchType::Stage => SearchQueryType::Stage,
        AgentSkySearchType::Kind => SearchQueryType::Kind,
        AgentSkySearchType::Language => SearchQueryType::Language,
        AgentSkySearchType::Docs => SearchQueryType::Docs,
        AgentSkySearchType::Symbol => SearchQueryType::Symbol,
        AgentSkySearchType::Path => SearchQueryType::Path,
        AgentSkySearchType::Recent => SearchQueryType::Recent,
    }
}

pub(super) fn star_kind(kind: AgentSkyStarKind) -> StarKind {
    match kind {
        AgentSkyStarKind::Behavior => StarKind::Behavior,
        AgentSkyStarKind::Test => StarKind::Test,
        AgentSkyStarKind::Contract => StarKind::Contract,
        AgentSkyStarKind::Invariant => StarKind::Invariant,
        AgentSkyStarKind::Config => StarKind::Config,
        AgentSkyStarKind::DataModel => StarKind::DataModel,
        AgentSkyStarKind::Flow => StarKind::Flow,
        AgentSkyStarKind::Decision => StarKind::Decision,
        AgentSkyStarKind::Glossary => StarKind::Glossary,
        AgentSkyStarKind::Gotcha => StarKind::Gotcha,
    }
}

fn structure_type(kind: AgentSkyStructureType) -> ConstellationType {
    match kind {
        AgentSkyStructureType::Feature => ConstellationType::Feature,
        AgentSkyStructureType::Component => ConstellationType::Component,
        AgentSkyStructureType::Contract => ConstellationType::Contract,
        AgentSkyStructureType::TestSuite => ConstellationType::TestSuite,
        AgentSkyStructureType::Decision => ConstellationType::Decision,
        AgentSkyStructureType::Hub => ConstellationType::Hub,
        AgentSkyStructureType::Glossary => ConstellationType::Glossary,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ikore_sky::observatory::ConstellationId;
    use ikore_sky::tools::{ToolErrorCode, authorize_sky_capability};
    use serde::{Serialize, de::DeserializeOwned};

    fn context() -> HostSearchContext {
        HostSearchContext {
            project_id: "project".to_owned(),
            branch_ref: "main".to_owned(),
            head_oid: "head".to_owned(),
            execution_id: "pipeline:run:step".to_owned(),
            active_feature_constellation: None,
            required_context_paths: Vec::new(),
            active_stage_role: None,
            stage_allowed_kinds: None,
        }
    }

    fn assert_wire_parity<C, S>(contract: C, sky: S)
    where
        C: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug,
        S: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug,
    {
        assert_eq!(
            serde_json::from_value::<S>(serde_json::to_value(&contract).unwrap()).unwrap(),
            sky
        );
        assert_eq!(
            serde_json::from_value::<C>(serde_json::to_value(&sky).unwrap()).unwrap(),
            contract
        );
    }

    #[derive(Debug)]
    struct WireEnumError {
        variants: &'static [&'static str],
    }

    impl std::fmt::Display for WireEnumError {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(
                formatter,
                "Expected an enum variant from {:?}",
                self.variants
            )
        }
    }

    impl std::error::Error for WireEnumError {}

    impl serde::de::Error for WireEnumError {
        fn custom<T: std::fmt::Display>(_message: T) -> Self {
            Self { variants: &[] }
        }

        fn unknown_variant(_value: &str, variants: &'static [&'static str]) -> Self {
            Self { variants }
        }
    }

    fn wire_names<T: DeserializeOwned>() -> std::collections::BTreeSet<&'static str> {
        let unknown_variant =
            serde::de::value::StrDeserializer::<WireEnumError>::new("__not_a_sky_transport_name__");
        let Err(error) = T::deserialize(unknown_variant) else {
            panic!("the probe must be rejected by the enum");
        };
        assert!(!error.variants.is_empty());
        error.variants.iter().copied().collect()
    }

    #[test]
    fn the_grant_and_sky_enums_agree_on_wire_names_both_ways() {
        assert_eq!(
            wire_names::<AgentSkySearchType>(),
            wire_names::<SearchQueryType>()
        );
        assert_eq!(wire_names::<AgentSkyStarKind>(), wire_names::<StarKind>());
        assert_eq!(
            wire_names::<AgentSkyStructureType>(),
            wire_names::<ConstellationType>()
        );
        for kind in AgentSkySearchType::ALL {
            assert_wire_parity(kind, search_type(kind));
        }
        for kind in AgentSkyStarKind::ALL {
            assert_wire_parity(kind, star_kind(kind));
        }
        for kind in AgentSkyStructureType::ALL {
            assert_wire_parity(kind, structure_type(kind));
        }
    }

    #[test]
    fn feature_search_requires_an_active_feature_and_obeys_configured_limits() {
        let grant = AgentSkyGrantV1 {
            search_types: vec![AgentSkySearchType::Feature, AgentSkySearchType::Project],
            query_limit: Some(20),
            proposal_limit: Some(0),
            ..Default::default()
        };
        let mut context = context();
        let effective = effective_sky_policy(Some(&grant), &context);
        assert_eq!(
            effective.capabilities,
            [SkyCapability::Search(SearchQueryType::Project)]
        );
        assert_eq!((effective.query_limit, effective.proposal_limit), (20, 0));
        context.active_feature_constellation = Some(ConstellationId("con_feature".to_owned()));
        assert!(
            effective_sky_policy(Some(&grant), &context)
                .capabilities
                .contains(&SkyCapability::Search(SearchQueryType::Feature))
        );
        let empty = effective_sky_policy(None, &context);
        assert!(empty.capabilities.is_empty());
        assert_eq!((empty.query_limit, empty.proposal_limit), (3, 12));
    }

    #[test]
    fn authorization_is_exact_by_search_type_star_kind_and_operation() {
        use SkyCapability::*;
        let grant = AgentSkyGrantV1 {
            search_types: vec![AgentSkySearchType::Kind],
            propose_star_kinds: vec![AgentSkyStarKind::Test],
            delete_star_kinds: vec![AgentSkyStarKind::Behavior],
            structure_types: vec![AgentSkyStructureType::Feature],
            ..Default::default()
        };
        let policy = effective_sky_policy(Some(&grant), &context());
        for allowed in [
            Search(SearchQueryType::Kind),
            ProposeStarsUpsert(StarKind::Test),
            ProposeStarsDelete(StarKind::Behavior),
            ProposeConstellationEnsure(ConstellationType::Feature),
            ProposeConstellationInspect(ConstellationType::Feature),
            ProposeConstellationSetProse(ConstellationType::Feature),
        ] {
            assert!(authorize_sky_capability(&policy, &allowed).is_ok());
        }
        for (denied, expected) in [
            (Search(SearchQueryType::Path), ToolErrorCode::TypeNotGranted),
            (ReadStar, ToolErrorCode::ToolNotGranted),
            (
                ProposeStarsUpsert(StarKind::Behavior),
                ToolErrorCode::KindNotGranted,
            ),
            (
                ProposeStarsDelete(StarKind::Test),
                ToolErrorCode::KindNotGranted,
            ),
            (
                ProposeConstellationEnsure(ConstellationType::Component),
                ToolErrorCode::ToolNotGranted,
            ),
        ] {
            assert_eq!(
                authorize_sky_capability(&policy, &denied)
                    .unwrap_err()
                    .error
                    .code,
                expected
            );
        }
    }

    #[test]
    fn tools_list_examples_validate_and_require_every_advertised_field() {
        use ikore_contracts::custom_pipeline::AgentSkyRole;
        use ikore_sky::tools::mcp::{McpAction, McpSession};
        use serde_json::Value;

        let mut context = context();
        context.active_feature_constellation = Some(ConstellationId("con_feature".to_owned()));
        let policy = effective_sky_policy(
            Some(&AgentSkyGrantV1::template(AgentSkyRole::Integrator)),
            &context,
        );
        let McpAction::Reply(reply) = McpSession::default()
            .handle(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#, &policy)
        else {
            panic!("tools/list must return the descriptors")
        };
        let tools = reply["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 4);
        for tool in tools {
            let schema = &tool["inputSchema"];
            let description = tool["description"].as_str().unwrap();
            let validator = jsonschema::validator_for(schema).unwrap();
            let wrapper = match tool["name"].as_str().unwrap() {
                "search" => Some("queries"),
                "propose_stars" => Some("items"),
                _ => None,
            };
            let choices = match wrapper {
                Some(key) => &schema["properties"][key]["items"]["oneOf"],
                None => &schema["oneOf"],
            };
            let examples = schema["examples"].as_array().unwrap();
            let expected = match tool["name"].as_str().unwrap() {
                "search" => 9,
                "propose_stars" => 11,
                "propose_constellation" => 9,
                _ => 1,
            };
            assert_eq!(examples.len(), expected);
            for example in examples {
                assert!(description.contains(&example.to_string()));
                assert!(validator.is_valid(example), "{example}");
                let value = wrapper.map_or(example, |key| &example[key][0]);
                let branch = choices
                    .as_array()
                    .map(|choices| {
                        choices
                            .iter()
                            .find(|branch| {
                                jsonschema::validator_for(branch).unwrap().is_valid(value)
                            })
                            .unwrap()
                    })
                    .unwrap_or(schema);
                for field in branch["required"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(Value::as_str)
                {
                    let mut invalid = example.clone();
                    let value = if let Some(key) = wrapper {
                        &mut invalid[key][0]
                    } else {
                        &mut invalid
                    };
                    value.as_object_mut().unwrap().remove(field);
                    assert!(!validator.is_valid(&invalid), "missing {field}: {invalid}");
                }
            }
        }
    }

    #[test]
    fn tools_list_omits_ungranted_search_types_kinds_and_operations() {
        use ikore_sky::tools::mcp::tools_for_policy;
        use serde_json::json;

        let grant = AgentSkyGrantV1 {
            search_types: vec![AgentSkySearchType::Project, AgentSkySearchType::Feature],
            propose_star_kinds: vec![AgentSkyStarKind::Test],
            ..Default::default()
        };
        let tools = tools_for_policy(&effective_sky_policy(Some(&grant), &context()));
        assert_eq!(tools.len(), 2);
        let search = jsonschema::validator_for(&tools[0]["inputSchema"]).unwrap();
        assert!(search.is_valid(&json!({"queries": [{"type": "project", "query": "shipping"}]})));
        assert!(!search.is_valid(&json!({"queries": [{"type": "feature", "query": "shipping"}]})));
        let write = jsonschema::validator_for(&tools[1]["inputSchema"]).unwrap();
        let item = tools[1]["inputSchema"]["examples"][0].clone();
        assert!(write.is_valid(&item));
        let mut wrong_kind = item;
        wrong_kind["items"][0]["kind"] = json!("behavior");
        assert!(!write.is_valid(&wrong_kind));
        assert!(!write.is_valid(&json!({"items": [{
            "op": "delete", "key": "drop", "constellation": "con_feature", "id": "star_test", "base": "base"
        }]})));

        let grant = AgentSkyGrantV1 {
            delete_star_kinds: vec![AgentSkyStarKind::Test],
            structure_types: vec![AgentSkyStructureType::Component],
            ..Default::default()
        };
        let tools = tools_for_policy(&effective_sky_policy(Some(&grant), &context()));
        let deletes = tools[0]["description"].as_str().unwrap();
        assert!(deletes.contains("for delete are [\"test\"]"));
        let structure = tools[1]["description"].as_str().unwrap();
        assert!(structure.contains("for inspect are [\"component\"]"));
        assert!(structure.contains("for set_prose are [\"component\"]"));
        let schema = jsonschema::validator_for(&tools[1]["inputSchema"]).unwrap();
        let mut ensure = tools[1]["inputSchema"]["examples"][0].clone();
        assert!(schema.is_valid(&ensure));
        ensure["type"] = json!("feature");
        assert!(!schema.is_valid(&ensure));
    }
}
