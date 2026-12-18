//! Feature 28 3G: the project charge and the architecture portrait (`N260`–`N275`).
//!
//! Each artifact carries its schema version; the host attaches its origin (`N61`, `N70`). Prose
//! stays in English. A value is either measured (it happened) or estimated (computed from what
//! was measured); the two never share a field.

use serde::{Deserialize, Serialize};

/// Version of [`ChargeEstimateV1`].
pub const CHARGE_ESTIMATE_SCHEMA_VERSION: u32 = 1;
/// Files one pass of the charge reads at most (`N262`).
pub const MAX_FILES_PER_PASS: u32 = 2_000;
/// Batches the charge runs as its sample before asking to go on (`N262`).
pub const SAMPLE_BATCHES: u32 = 2;

/// Why a file of the project is not read by the charge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExclusionReason {
    /// A language outside the six Sky maps.
    UnsupportedLanguage,
    /// Larger than a file Sky reads.
    TooLarge,
    /// Ignored by the repository or a sensitive file Sky never reads.
    Ignored,
    /// Not text.
    Binary,
}

/// Files left out for one reason, with a few of them as examples.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChargeExclusionV1 {
    pub reason: ExclusionReason,
    pub files: u32,
    #[serde(default)]
    pub examples: Vec<String>,
}

/// What the app counts before any model call (0 tokens).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChargeCountsV1 {
    pub eligible_files: u32,
    pub public_symbols: u32,
    pub symbols_without_star: u32,
    pub regions: u32,
    pub batches: u32,
    pub passes: u32,
    pub symbols_per_batch: u32,
    #[serde(default)]
    pub excluded: Vec<ChargeExclusionV1>,
}

/// What the sample batches measured.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChargeSampleV1 {
    pub batches: u32,
    pub symbols: u32,
    pub duration_ms: u64,
    /// Absent when the CLI reported no usage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u64>,
}

/// The rest of the charge, computed from the sample (`N102`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChargeProjectionV1 {
    pub remaining_batches: u32,
    pub remaining_symbols: u32,
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u64>,
    /// Share of the account's quota, only when the provider reports it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota_percent: Option<u8>,
}

/// The charge's count, its measured sample and the estimate of the rest (`N262`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChargeEstimateV1 {
    pub schema_version: u32,
    pub counts: ChargeCountsV1,
    /// Measured: absent until the sample ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample: Option<ChargeSampleV1>,
    /// Estimated from the sample: absent until it ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimate: Option<ChargeProjectionV1>,
}

impl ChargeEstimateV1 {
    /// The estimate of the rest from a measured sample, scaled by symbols.
    pub fn project(counts: &ChargeCountsV1, sample: &ChargeSampleV1) -> ChargeProjectionV1 {
        let remaining_symbols = counts.symbols_without_star;
        let per_batch = counts.symbols_per_batch.max(1);
        let remaining_batches = remaining_symbols.div_ceil(per_batch);
        let scale = |value: u64| -> u64 {
            if sample.symbols == 0 {
                0
            } else {
                value.saturating_mul(u64::from(remaining_symbols)) / u64::from(sample.symbols)
            }
        };
        ChargeProjectionV1 {
            remaining_batches,
            remaining_symbols,
            duration_ms: scale(sample.duration_ms),
            tokens: sample.tokens.map(scale),
            quota_percent: None,
        }
    }
}

/// Version of [`ArchitectureFactsV1`], [`ArchitectureMapV1`], [`ObservedDecisionV1`] and
/// [`ArchitectureRuleV1`].
pub const ARCHITECTURE_SCHEMA_VERSION: u32 = 1;
/// Proposals one charge puts in the developer's queue, editable (`N275`).
pub const DEFAULT_PROPOSAL_LIMIT: u32 = 15;
/// Cases a rule needs, with no exception (`N270`). Provisional until BB1 measures it.
pub const RULE_MIN_CASES: u32 = 5;
/// Cases a near rule needs (`N270`). Provisional until BB1 measures it.
pub const NEAR_RULE_MIN_CASES: u32 = 20;
/// Share of cases a near rule needs, in percent (`N270`). Provisional until BB1 measures it.
pub const NEAR_RULE_MIN_PERCENT: u32 = 90;
/// Sky queries the Teodolito starts with (`N226`), editable. Provisional until BB1.
pub const TEODOLITO_SKY_QUERIES: i64 = 3;
/// The sentence a part without a dependency graph says in the portrait (`N269`).
pub const NOT_MEASURED: &str = "Dependencies not measured in this part.";
/// The mark of a portrait written with a light model only (`N265`).
pub const LIGHT_MODEL_MARK: &str =
    "Written with a light model: the project allows no stronger one.";

/// Where a fact or a decision sits in the portrait's zoom (`N268`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArchitectureLevel {
    System,
    Parts,
    Modules,
}

/// The unit a dependency fact counts between: the workspace's packages or Sky's Regions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphScope {
    Parts,
    Regions,
}

impl GraphScope {
    /// The level of the portrait a fact of this scope belongs to.
    pub fn level(self) -> ArchitectureLevel {
        match self {
            Self::Parts => ArchitectureLevel::Parts,
            Self::Regions => ArchitectureLevel::Modules,
        }
    }
}

/// A package of the workspace (a crate, an app) or the project itself when it has none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PartFactV1 {
    pub name: String,
    /// The package's directory, `.` for the repository root.
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<String>,
    pub files: u32,
    /// Files in a language the graph reads (Rust, TypeScript and TSX, `ADR-009`).
    pub measured_files: u32,
}

/// A Region of Sky inside a part.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RegionFactV1 {
    pub region: String,
    pub part: String,
    pub files: u32,
    pub measured_files: u32,
}

/// Imports from the files of one unit to another, counted by source file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EdgeFactV1 {
    pub from: String,
    pub to: String,
    /// Files of `from` that import something of `to`.
    pub files: u32,
}

/// A place to start reading (`N268`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EntryPointV1 {
    pub part: String,
    pub path: String,
    /// `binary`, `library` or `manifest`.
    pub kind: String,
}

/// A dependency a part's manifest declares.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TechnologyV1 {
    pub part: String,
    pub name: String,
}

/// A document of the repository the Teodolito reads (`N272`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DocumentFactV1 {
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
}

/// A part of the project whose dependencies the app could not measure, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UnmeasuredV1 {
    pub part: String,
    pub reason: String,
}

/// What the app computes at zero tokens before the Teodolito writes (`N269`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchitectureFactsV1 {
    pub schema_version: u32,
    pub head_oid: String,
    pub parts: Vec<PartFactV1>,
    pub regions: Vec<RegionFactV1>,
    pub part_edges: Vec<EdgeFactV1>,
    pub region_edges: Vec<EdgeFactV1>,
    /// Groups of parts that import one another in a circle.
    pub part_cycles: Vec<Vec<String>>,
    pub region_cycles: Vec<Vec<String>>,
    pub entry_points: Vec<EntryPointV1>,
    pub technologies: Vec<TechnologyV1>,
    pub documents: Vec<DocumentFactV1>,
    pub unmeasured: Vec<UnmeasuredV1>,
    /// Imports of measured files the resolution could not place (unresolved or ambiguous): a
    /// file with one may hide a dependency.
    pub unresolved_imports: u32,
    /// True while the import graph is still being resolved: the counts may grow.
    pub partial: bool,
}

/// A fact of the graph a decision stands on; the app counts it again (`N269`). Each fact
/// counts cases and exceptions the same way for the Teodolito and for the app.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "fact", deny_unknown_fields)]
pub enum FactCitationV1 {
    /// No file of `from` imports anything of `to`. Cases: the measured files of `from`;
    /// exceptions: those that do.
    NoDependency {
        scope: GraphScope,
        from: String,
        to: String,
    },
    /// The files of `from` import only from `from` itself and the units in `allowed`. Cases:
    /// the measured files of `from`; exceptions: those that import from elsewhere.
    AllowedDependencies {
        scope: GraphScope,
        from: String,
        allowed: Vec<String>,
    },
    /// The units import one another in no circle. Cases: the units with measured files;
    /// exceptions: the units in a circle.
    NoCycle { scope: GraphScope },
    /// Files whose name matches `pattern` (one `*` wildcard) live under one of `within`.
    /// Cases: the matching files; exceptions: those outside.
    Location {
        pattern: String,
        within: Vec<String>,
    },
    /// Only the `parts` declare `dependency` in their manifest. Cases: the parts with a
    /// manifest; exceptions: the other parts that declare it.
    DependencyOnlyIn {
        dependency: String,
        parts: Vec<String>,
    },
}

impl FactCitationV1 {
    /// The level of the portrait the fact belongs to.
    pub fn level(&self) -> ArchitectureLevel {
        match self {
            Self::NoDependency { scope, .. }
            | Self::AllowedDependencies { scope, .. }
            | Self::NoCycle { scope } => scope.level(),
            Self::Location { .. } => ArchitectureLevel::Modules,
            Self::DependencyOnlyIn { .. } => ArchitectureLevel::System,
        }
    }
}

/// Rule, near rule, or a pattern that stays a fact (`N270`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleBand {
    Rule,
    NearRule,
    Fact,
}

impl RuleBand {
    /// The band of a pattern with `cases` and `exceptions`, by the provisional cuts.
    pub fn classify(cases: u32, exceptions: u32) -> Self {
        if cases == 0 || exceptions > cases {
            return Self::Fact;
        }
        if exceptions == 0 && cases >= RULE_MIN_CASES {
            return Self::Rule;
        }
        let kept = u64::from(cases - exceptions);
        if exceptions > 0
            && cases >= NEAR_RULE_MIN_CASES
            && kept * 100 >= u64::from(cases) * u64::from(NEAR_RULE_MIN_PERCENT)
        {
            return Self::NearRule;
        }
        Self::Fact
    }
}

/// Who checks an accepted rule (`N271`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleChecker {
    /// The app, at zero tokens: dependency direction, cycles, location, manifest.
    App,
    /// An agent: the Forge's M6 and the Integrator at the close.
    Agent,
}

/// Where a decision comes from (`N272`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionOrigin {
    Observed,
    Declared,
    /// Written in a document and seen in the code: one card with both.
    Both,
}

/// The passage of a repository document a declared decision quotes.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DocumentQuoteV1 {
    pub path: String,
    pub excerpt: String,
}

/// One decision the Teodolito proposes (`N266`, `N270`–`N272`). The cases, the exceptions and
/// the band it states are checked again by the app, which keeps its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ObservedDecisionV1 {
    /// A short kebab-case key, unique in the answer.
    pub key: String,
    pub title: String,
    pub statement: String,
    pub checker: RuleChecker,
    pub origin: DecisionOrigin,
    pub citation: FactCitationV1,
    pub cases: u32,
    #[serde(default)]
    pub exceptions: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document: Option<DocumentQuoteV1>,
}

/// The portrait in three levels for the `Map` of the `hub` (`N268`). English prose.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchitectureMapV1 {
    /// What the project is and what it talks to outside.
    pub system: String,
    /// The parts, the role of each and the arrows between them.
    pub parts: String,
    /// The modules of each part, with the arrows and the summaries of layer 3.
    pub modules: String,
    /// Where to start reading.
    pub start_here: String,
}

/// The Teodolito's whole answer: the portrait and its proposals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchitecturePortraitV1 {
    pub map: ArchitectureMapV1,
    #[serde(default)]
    pub decisions: Vec<ObservedDecisionV1>,
}

/// An exception the developer accepted with a rule; a debt is meant to be fixed (`N270`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuleExceptionV1 {
    pub path: String,
    pub debt: bool,
    /// A temporary exception ends on this date (`YYYY-MM-DD`) or time (`N286`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    /// The condition under which the exception is reviewed (`N286`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<String>,
}

/// An arrow a task declares it adds (`N283`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeclaredDependencyV1 {
    pub scope: GraphScope,
    pub from: String,
    pub to: String,
}

/// A module a task declares it touches: a part or a Region (`N283`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FitUnitV1 {
    pub scope: GraphScope,
    pub name: String,
}

/// An exception an approved break grants to one rule (`N290`): a file, or a unit for a rule
/// counted by units (a cycle, a manifest dependency).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BreakExceptionV1 {
    pub rule: String,
    pub path: String,
}

/// The fit a task declares and carries to its close (`N283`, `N290`): the modules it touches,
/// the arrows it adds, the accepted rules it touches and, after an approved break, the exceptions
/// the break grants, rule by rule. Recorded per pulsation when the task is dispatched.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FitDeclarationV1 {
    #[serde(default)]
    pub modules: Vec<FitUnitV1>,
    #[serde(default)]
    pub dependencies: Vec<DeclaredDependencyV1>,
    #[serde(default)]
    pub touched_rules: Vec<String>,
    #[serde(default)]
    pub break_exceptions: Vec<BreakExceptionV1>,
}

/// An accepted rule, as the app's engine checks it (`N273`, `N271`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchitectureRuleV1 {
    pub schema_version: u32,
    pub id: String,
    pub statement: String,
    pub checker: RuleChecker,
    pub expression: FactCitationV1,
    #[serde(default)]
    pub exceptions: Vec<RuleExceptionV1>,
    /// The `decision` Constellation the rule lives in.
    pub constellation: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts(symbols: u32) -> ChargeCountsV1 {
        ChargeCountsV1 {
            eligible_files: 10,
            public_symbols: symbols,
            symbols_without_star: symbols,
            regions: 2,
            batches: symbols.div_ceil(12),
            passes: 1,
            symbols_per_batch: 12,
            excluded: Vec::new(),
        }
    }

    #[test]
    fn the_estimate_scales_the_measured_sample_and_keeps_unknown_tokens_unknown() {
        let sample = ChargeSampleV1 {
            batches: 2,
            symbols: 24,
            duration_ms: 48_000,
            tokens: Some(12_000),
        };
        let rest = ChargeEstimateV1::project(&counts(120), &sample);
        assert_eq!(rest.remaining_batches, 10);
        assert_eq!(rest.duration_ms, 240_000);
        assert_eq!(rest.tokens, Some(60_000));
        assert_eq!(
            rest.quota_percent, None,
            "only when the provider reports it"
        );
        let unknown = ChargeEstimateV1::project(
            &counts(120),
            &ChargeSampleV1 {
                tokens: None,
                ..sample
            },
        );
        assert_eq!(unknown.tokens, None);
    }

    #[test]
    fn the_bands_follow_the_provisional_cuts() {
        assert_eq!(RuleBand::classify(5, 0), RuleBand::Rule);
        assert_eq!(RuleBand::classify(4, 0), RuleBand::Fact, "too few cases");
        assert_eq!(RuleBand::classify(20, 2), RuleBand::NearRule);
        assert_eq!(RuleBand::classify(20, 3), RuleBand::Fact, "below 90%");
        assert_eq!(RuleBand::classify(19, 1), RuleBand::Fact, "too few cases");
        assert_eq!(RuleBand::classify(0, 0), RuleBand::Fact);
    }

    #[test]
    fn a_citation_is_strict_tagged_json() {
        let citation: FactCitationV1 = serde_json::from_str(
            r#"{"fact":"no_dependency","scope":"parts","from":"api","to":"db"}"#,
        )
        .unwrap();
        assert_eq!(citation.level(), ArchitectureLevel::Parts);
        assert!(
            serde_json::from_str::<FactCitationV1>(
                r#"{"fact":"no_dependency","scope":"parts","from":"api","to":"db","extra":1}"#
            )
            .is_err()
        );
    }
}
