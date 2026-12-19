//! BB1, the charge benchmark (`N291`, `I86`): the written rules of the Ikore repository as the
//! reference, and the score of what the Teodolito proposed against them.
//!
//! The reference is `scripts/check-crate-boundaries.ps1` and the crate table of `AGENTS.md`,
//! written as the facts the portrait cites. A reference rule is found when an accepted or proposed
//! decision implies it: `no_dependency(a, b)` follows from `allowed_dependencies(a, X)` without
//! `b`; `allowed_dependencies(a, R)` follows from `allowed_dependencies(a, X)` with `X` inside
//! `R`. A proposal that implies no reference rule is "outside the written reference": the report
//! counts it for the developer to judge, it is not called false by the app.

use std::collections::BTreeSet;

use ikore_contracts::architecture::{FactCitationV1, GraphScope, ObservedDecisionV1};
use serde::{Deserialize, Serialize};

/// A written rule of the Ikore repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReferenceRule {
    pub id: String,
    /// Where it is written.
    pub source: String,
    pub citation: FactCitationV1,
}

fn allowed(id: &str, source: &str, from: &str, to: &[&str]) -> ReferenceRule {
    ReferenceRule {
        id: id.to_owned(),
        source: source.to_owned(),
        citation: FactCitationV1::AllowedDependencies {
            scope: GraphScope::Parts,
            from: from.to_owned(),
            allowed: to.iter().map(|unit| (*unit).to_owned()).collect(),
        },
    }
}

fn never(id: &str, source: &str, from: &str, to: &str) -> ReferenceRule {
    ReferenceRule {
        id: id.to_owned(),
        source: source.to_owned(),
        citation: FactCitationV1::NoDependency {
            scope: GraphScope::Parts,
            from: from.to_owned(),
            to: to.to_owned(),
        },
    }
}

/// The written rules of the Ikore repository, as facts of its crate graph.
pub fn ikore_reference() -> Vec<ReferenceRule> {
    const SCRIPT: &str = "scripts/check-crate-boundaries.ps1";
    const TABLE: &str = "AGENTS.md (crate table)";
    vec![
        never("core-without-ui", SCRIPT, "ikore-core", "ikore-ui"),
        never("core-without-app", SCRIPT, "ikore-core", "ikore-app"),
        allowed("contracts-leaf", SCRIPT, "ikore-contracts", &[]),
        allowed("mcp-std-only", SCRIPT, "ikore-mcp", &[]),
        allowed(
            "text-policy-on-contracts",
            SCRIPT,
            "ikore-text-policy",
            &["ikore-contracts"],
        ),
        allowed(
            "sky-on-text-policy",
            SCRIPT,
            "ikore-sky",
            &["ikore-text-policy"],
        ),
        allowed(
            "terminal-on-contracts",
            SCRIPT,
            "ikore-terminal",
            &["ikore-contracts"],
        ),
        allowed("voice-leaf", SCRIPT, "ikore-voice", &[]),
        ReferenceRule {
            id: "no-crate-cycle".into(),
            source: SCRIPT.into(),
            citation: FactCitationV1::NoCycle {
                scope: GraphScope::Parts,
            },
        },
        allowed("editor-leaf", TABLE, "ikore-editor", &[]),
        allowed(
            "core-dependencies",
            TABLE,
            "ikore-core",
            &[
                "ikore-contracts",
                "ikore-text-policy",
                "ikore-terminal",
                "ikore-voice",
                "ikore-sky",
            ],
        ),
        allowed(
            "app-dependencies",
            TABLE,
            "ikore-app",
            &["ikore-core", "ikore-ui"],
        ),
    ]
}

/// Whether a proposed fact implies a reference fact.
pub fn implies(proposed: &FactCitationV1, reference: &FactCitationV1) -> bool {
    use FactCitationV1 as Fact;
    match (proposed, reference) {
        (
            Fact::NoDependency { scope, from, to },
            Fact::NoDependency {
                scope: wanted_scope,
                from: wanted_from,
                to: wanted_to,
            },
        ) => scope == wanted_scope && from == wanted_from && to == wanted_to,
        (
            Fact::AllowedDependencies {
                scope,
                from,
                allowed,
            },
            Fact::NoDependency {
                scope: wanted_scope,
                from: wanted_from,
                to,
            },
        ) => scope == wanted_scope && from == wanted_from && !allowed.contains(to),
        (
            Fact::AllowedDependencies {
                scope,
                from,
                allowed,
            },
            Fact::AllowedDependencies {
                scope: wanted_scope,
                from: wanted_from,
                allowed: wanted,
            },
        ) => {
            let wanted: BTreeSet<&String> = wanted.iter().collect();
            scope == wanted_scope
                && from == wanted_from
                && allowed.iter().all(|unit| wanted.contains(unit))
        }
        (Fact::NoCycle { scope }, Fact::NoCycle { scope: wanted }) => scope == wanted,
        _ => proposed == reference,
    }
}

/// How the Teodolito's proposals compare with the written rules.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bb1Score {
    pub reference: usize,
    pub found: Vec<String>,
    pub missed: Vec<String>,
    /// Proposals that imply no written rule, by key: for the developer to judge.
    pub outside_reference: Vec<String>,
}

/// Scores the decisions of one portrait against the reference.
pub fn score(decisions: &[ObservedDecisionV1], reference: &[ReferenceRule]) -> Bb1Score {
    let mut result = Bb1Score {
        reference: reference.len(),
        ..Bb1Score::default()
    };
    for rule in reference {
        if decisions
            .iter()
            .any(|decision| implies(&decision.citation, &rule.citation))
        {
            result.found.push(rule.id.clone());
        } else {
            result.missed.push(rule.id.clone());
        }
    }
    for decision in decisions {
        if !reference
            .iter()
            .any(|rule| implies(&decision.citation, &rule.citation))
        {
            result.outside_reference.push(decision.key.clone());
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use ikore_contracts::architecture::{DecisionOrigin, RuleChecker};

    use super::*;

    fn decision(key: &str, citation: FactCitationV1) -> ObservedDecisionV1 {
        ObservedDecisionV1 {
            key: key.into(),
            title: key.into(),
            statement: key.into(),
            checker: RuleChecker::App,
            origin: DecisionOrigin::Observed,
            citation,
            cases: 10,
            exceptions: Vec::new(),
            document: None,
        }
    }

    #[test]
    fn a_narrower_allowed_list_implies_the_written_rule_and_its_prohibitions() {
        let core = FactCitationV1::AllowedDependencies {
            scope: GraphScope::Parts,
            from: "ikore-core".into(),
            allowed: vec!["ikore-contracts".into(), "ikore-sky".into()],
        };
        let reference = ikore_reference();
        let score = score(&[decision("core", core)], &reference);
        assert!(score.found.contains(&"core-without-ui".to_owned()));
        assert!(score.found.contains(&"core-without-app".to_owned()));
        assert!(score.found.contains(&"core-dependencies".to_owned()));
        assert!(score.outside_reference.is_empty());
        assert_eq!(score.found.len() + score.missed.len(), reference.len());
    }

    #[test]
    fn a_wider_list_or_another_crate_implies_nothing_and_is_outside_the_reference() {
        let wider = FactCitationV1::AllowedDependencies {
            scope: GraphScope::Parts,
            from: "ikore-sky".into(),
            allowed: vec!["ikore-text-policy".into(), "ikore-core".into()],
        };
        let other = FactCitationV1::Location {
            pattern: "*_tests.rs".into(),
            within: vec!["crates".into()],
        };
        let score = score(
            &[decision("sky", wider), decision("tests", other)],
            &ikore_reference(),
        );
        assert!(score.missed.contains(&"sky-on-text-policy".to_owned()));
        assert_eq!(score.outside_reference, ["sky", "tests"]);
    }

    #[test]
    fn every_written_crate_rule_is_in_the_reference() {
        let reference = ikore_reference();
        let ids: BTreeSet<&str> = reference.iter().map(|rule| rule.id.as_str()).collect();
        assert_eq!(ids.len(), reference.len(), "ids are unique");
        for crate_name in [
            "ikore-core",
            "ikore-contracts",
            "ikore-mcp",
            "ikore-text-policy",
            "ikore-sky",
            "ikore-terminal",
            "ikore-voice",
        ] {
            assert!(
                reference.iter().any(|rule| match &rule.citation {
                    FactCitationV1::AllowedDependencies { from, .. }
                    | FactCitationV1::NoDependency { from, .. } => from == crate_name,
                    _ => false,
                }),
                "{crate_name}"
            );
        }
    }
}
