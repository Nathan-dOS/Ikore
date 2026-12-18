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
}
