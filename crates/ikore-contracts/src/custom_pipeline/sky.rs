//! Wire grants for a pipeline agent (`ST-R03`, Sky slice 4f).

use std::collections::HashSet;
use std::hash::Hash;

use serde::{Deserialize, Serialize};

use super::PipelineValidationError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentSkySearchType {
    Project,
    Feature,
    Stage,
    Kind,
    Language,
    Docs,
    Symbol,
    Path,
    Recent,
}

impl AgentSkySearchType {
    pub const ALL: [Self; 9] = [
        Self::Project,
        Self::Feature,
        Self::Stage,
        Self::Kind,
        Self::Language,
        Self::Docs,
        Self::Symbol,
        Self::Path,
        Self::Recent,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AgentSkyStarKind {
    Behavior,
    Test,
    Contract,
    Invariant,
    Config,
    DataModel,
    Flow,
    Decision,
    Glossary,
    Gotcha,
}

impl AgentSkyStarKind {
    pub const ALL: [Self; 10] = [
        Self::Behavior,
        Self::Test,
        Self::Contract,
        Self::Invariant,
        Self::Config,
        Self::DataModel,
        Self::Flow,
        Self::Decision,
        Self::Glossary,
        Self::Gotcha,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AgentSkyStructureType {
    Feature,
    Component,
    Contract,
    TestSuite,
    Decision,
    Hub,
    Glossary,
}

impl AgentSkyStructureType {
    pub const ALL: [Self; 7] = [
        Self::Feature,
        Self::Component,
        Self::Contract,
        Self::TestSuite,
        Self::Decision,
        Self::Hub,
        Self::Glossary,
    ];
}

/// A role in the static V3 stage weights table. Integrator and Learning use its default weights.
/// What an agent may do with a Constellation type it is granted (`N231`). A grant that names
/// none may do all three, as before.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentSkyStructureOp {
    Ensure,
    Inspect,
    SetProse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentSkyRole {
    Intake,
    Specification,
    Contract,
    Code,
    Test,
    Integrator,
    Learning,
}

impl AgentSkyRole {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Intake => "Intake",
            Self::Specification => "Specification",
            Self::Contract => "Contract",
            Self::Code => "Code",
            Self::Test => "Test",
            Self::Integrator => "Integrator",
            Self::Learning => "Learning",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentSkyStageProfileV1 {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<AgentSkyRole>,
    #[serde(default)]
    pub kinds: Vec<AgentSkyStarKind>,
}

/// Explicit Sky capabilities for one step. A missing grant grants no capabilities.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentSkyGrantV1 {
    #[serde(default)]
    pub search_types: Vec<AgentSkySearchType>,
    #[serde(default)]
    pub read_star: bool,
    #[serde(default)]
    pub propose_star_kinds: Vec<AgentSkyStarKind>,
    #[serde(default)]
    pub delete_star_kinds: Vec<AgentSkyStarKind>,
    #[serde(default)]
    pub structure_types: Vec<AgentSkyStructureType>,
    /// The Constellation operations of `structure_types`; empty means all of them (`N231`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub structure_ops: Vec<AgentSkyStructureOp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query_limit: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal_limit: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<AgentSkyStageProfileV1>,
}

pub const DEFAULT_SKY_QUERY_LIMIT: u32 = 3;
pub const DEFAULT_SKY_PROPOSAL_LIMIT: u32 = 12;

impl AgentSkyGrantV1 {
    pub fn template(role: AgentSkyRole) -> Self {
        use AgentSkySearchType as Search;
        use AgentSkyStarKind as Kind;

        let stage = |kinds| {
            Some(AgentSkyStageProfileV1 {
                role: Some(role),
                kinds,
            })
        };
        let mut grant = match role {
            AgentSkyRole::Intake => Self {
                search_types: vec![Search::Project, Search::Docs],
                ..Self::default()
            },
            AgentSkyRole::Specification => Self {
                search_types: vec![Search::Project, Search::Feature, Search::Docs, Search::Kind],
                read_star: true,
                propose_star_kinds: Kind::ALL
                    .into_iter()
                    .filter(|kind| !matches!(kind, Kind::Contract | Kind::Test))
                    .collect(),
                ..Self::default()
            },
            AgentSkyRole::Contract => Self {
                search_types: vec![Search::Feature, Search::Stage, Search::Symbol],
                read_star: true,
                propose_star_kinds: vec![Kind::Contract],
                stage: stage(vec![
                    Kind::Contract,
                    Kind::Invariant,
                    Kind::DataModel,
                    Kind::Behavior,
                ]),
                ..Self::default()
            },
            AgentSkyRole::Code => Self {
                search_types: vec![Search::Feature, Search::Symbol, Search::Path],
                read_star: true,
                ..Self::default()
            },
            AgentSkyRole::Test => Self {
                search_types: vec![Search::Feature, Search::Stage, Search::Kind],
                propose_star_kinds: vec![Kind::Test],
                stage: stage(vec![
                    Kind::Test,
                    Kind::Behavior,
                    Kind::Invariant,
                    Kind::Gotcha,
                ]),
                ..Self::default()
            },
            AgentSkyRole::Integrator | AgentSkyRole::Learning => Self {
                search_types: Search::ALL.to_vec(),
                read_star: true,
                propose_star_kinds: Kind::ALL.to_vec(),
                delete_star_kinds: Kind::ALL.to_vec(),
                structure_types: AgentSkyStructureType::ALL.to_vec(),
                query_limit: Some(6),
                stage: stage(Kind::ALL.to_vec()),
                ..Self::default()
            },
        };
        grant
            .query_limit
            .get_or_insert(i64::from(DEFAULT_SKY_QUERY_LIMIT));
        grant.proposal_limit = Some(i64::from(DEFAULT_SKY_PROPOSAL_LIMIT));
        grant
    }

    /// Validates the grant bounds; reused by the Feature 28 pipeline file (`PipelineFileV1`).
    pub fn validate(&self, step_id: &str, errors: &mut Vec<PipelineValidationError>) {
        let mut reject = |code, message| {
            errors.push(PipelineValidationError::new(code, Some(step_id), message));
        };
        if self
            .query_limit
            .is_some_and(|limit| !(1..=20).contains(&limit))
        {
            reject(
                "sky_query_limit_out_of_range",
                "Sky query limit must be between 1 and 20.",
            );
        }
        if self
            .proposal_limit
            .is_some_and(|limit| !(0..=50).contains(&limit))
        {
            reject(
                "sky_proposal_limit_out_of_range",
                "Sky proposal limit must be between 0 and 50.",
            );
        }
        if (self.search_types.contains(&AgentSkySearchType::Stage) || self.stage.is_some())
            && self.stage.as_ref().and_then(|stage| stage.role).is_none()
        {
            reject(
                "sky_stage_profile_required",
                "Sky stage search requires a stage role.",
            );
        }
        if self
            .stage
            .as_ref()
            .is_some_and(|stage| stage.kinds.is_empty())
        {
            reject(
                "sky_stage_kinds_empty",
                "The Sky stage profile must grant at least one Star kind.",
            );
        }
        if has_duplicates(&self.search_types)
            || has_duplicates(&self.propose_star_kinds)
            || has_duplicates(&self.delete_star_kinds)
            || has_duplicates(&self.structure_types)
            || has_duplicates(&self.structure_ops)
            || self
                .stage
                .as_ref()
                .is_some_and(|stage| has_duplicates(&stage.kinds))
        {
            reject(
                "sky_duplicate_grant",
                "A Sky grant contains a duplicate type or Star kind.",
            );
        }
    }
}

fn has_duplicates<T: Eq + Hash>(values: &[T]) -> bool {
    let mut seen = HashSet::new();
    values.iter().any(|value| !seen.insert(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_match_the_role_grants() {
        use AgentSkyRole::*;
        use AgentSkySearchType as Search;
        use AgentSkyStarKind as Kind;

        let cases = [
            (
                Intake,
                vec![Search::Project, Search::Docs],
                false,
                vec![],
                vec![],
            ),
            (
                Specification,
                vec![Search::Project, Search::Feature, Search::Docs, Search::Kind],
                true,
                vec![
                    Kind::Behavior,
                    Kind::Invariant,
                    Kind::Config,
                    Kind::DataModel,
                    Kind::Flow,
                    Kind::Decision,
                    Kind::Glossary,
                    Kind::Gotcha,
                ],
                vec![],
            ),
            (
                Contract,
                vec![Search::Feature, Search::Stage, Search::Symbol],
                true,
                vec![Kind::Contract],
                vec![
                    Kind::Contract,
                    Kind::Invariant,
                    Kind::DataModel,
                    Kind::Behavior,
                ],
            ),
            (
                Code,
                vec![Search::Feature, Search::Symbol, Search::Path],
                true,
                vec![],
                vec![],
            ),
            (
                Test,
                vec![Search::Feature, Search::Stage, Search::Kind],
                false,
                vec![Kind::Test],
                vec![Kind::Test, Kind::Behavior, Kind::Invariant, Kind::Gotcha],
            ),
            (
                Integrator,
                Search::ALL.to_vec(),
                true,
                Kind::ALL.to_vec(),
                Kind::ALL.to_vec(),
            ),
            (
                Learning,
                Search::ALL.to_vec(),
                true,
                Kind::ALL.to_vec(),
                Kind::ALL.to_vec(),
            ),
        ];
        for (role, searches, read_star, writes, stage_kinds) in cases {
            let grant = AgentSkyGrantV1::template(role);
            assert_eq!(grant.search_types, searches, "{role:?}");
            assert_eq!(grant.read_star, read_star, "{role:?}");
            assert_eq!(grant.propose_star_kinds, writes, "{role:?}");
            assert_eq!(
                grant.stage,
                (!stage_kinds.is_empty()).then_some(AgentSkyStageProfileV1 {
                    role: Some(role),
                    kinds: stage_kinds,
                })
            );
            if matches!(role, Integrator | Learning) {
                assert_eq!(grant.delete_star_kinds, Kind::ALL);
                assert_eq!(grant.structure_types, AgentSkyStructureType::ALL);
                assert_eq!(grant.query_limit, Some(6));
            } else {
                assert!(grant.delete_star_kinds.is_empty());
                assert!(grant.structure_types.is_empty());
                assert_eq!(grant.query_limit, Some(3));
            }
            assert_eq!(grant.proposal_limit, Some(12));
            let mut errors = Vec::new();
            grant.validate("agent", &mut errors);
            assert!(errors.is_empty(), "{errors:?}");
        }
    }
}
