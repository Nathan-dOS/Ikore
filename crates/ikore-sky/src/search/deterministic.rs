//! Deterministic embedding and token-count doubles for offline tests and the benchmark harness (`4-Q45`).
//!
//! The provider turns the terms of a text into a unit vector of the pinned dimension by hashing,
//! so two texts that share terms have a positive cosine and the result never depends on a
//! network, a model, or the clock. It is not a quality baseline: real measurements belong to
//! Layer 5 and use the real model.

use crate::index::{
    DocumentTokenCounter, EmbeddingModelPin, EmbeddingProvider, IndexError, pinned_embedding_model,
    ratified_embedding_prefixes,
};

/// Hashes the terms of each input into a normalized vector of the pinned dimension.
#[derive(Debug, Clone)]
pub struct HashingEmbeddingProvider {
    digest: String,
    dimension: usize,
}

impl HashingEmbeddingProvider {
    /// A provider that reports the pinned manifest digest.
    pub fn new() -> Self {
        let pin = pinned_embedding_model();
        Self {
            digest: pin.manifest_sha256,
            dimension: pin.dimension,
        }
    }

    /// A provider that reports another digest, to exercise the digest check.
    pub fn with_digest(digest: impl Into<String>) -> Self {
        Self {
            digest: digest.into(),
            ..Self::new()
        }
    }

    /// The vector of one input, without a provider call.
    pub fn vector_for(&self, input: &str) -> Vec<f32> {
        let prefixes = ratified_embedding_prefixes();
        let text = input
            .strip_prefix(prefixes.query.as_str())
            .or_else(|| input.strip_prefix(prefixes.document.as_str()))
            .unwrap_or(input);
        let mut vector = vec![0.0_f64; self.dimension];
        let mut terms = 0_usize;
        for term in text
            .split(|ch: char| !ch.is_alphanumeric())
            .filter(|term| !term.is_empty())
        {
            let hash = fnv1a(&term.to_lowercase());
            let bucket = (hash % self.dimension as u64) as usize;
            let side = ((hash >> 32) % self.dimension as u64) as usize;
            vector[bucket] += 1.0;
            vector[side] += 0.5;
            terms += 1;
        }
        if terms == 0 {
            vector[0] = 1.0;
        }
        let norm = vector.iter().map(|value| value * value).sum::<f64>().sqrt();
        vector
            .into_iter()
            .map(|value| (value / norm) as f32)
            .collect()
    }
}

impl Default for HashingEmbeddingProvider {
    fn default() -> Self {
        Self::new()
    }
}

fn fnv1a(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

impl EmbeddingProvider for HashingEmbeddingProvider {
    fn embed_batch(
        &mut self,
        inputs: &[String],
        _keep_alive: &str,
    ) -> Result<Vec<Vec<f32>>, IndexError> {
        Ok(inputs.iter().map(|input| self.vector_for(input)).collect())
    }

    fn check_model_digest(&mut self) -> Result<String, IndexError> {
        Ok(self.digest.clone())
    }
}

/// Counts whitespace-separated words as content tokens.
///
/// This is an approximation for [`HashingEmbeddingProvider`] and its tests only. The weight of a
/// chunk in a document vector is its exact token count, so any run with a real model must bring
/// the exact tokenizer counter of `4-Q38` instead.
#[derive(Debug, Clone, Copy, Default)]
pub struct WordTokenCounter;

impl DocumentTokenCounter for WordTokenCounter {
    fn count_content_tokens(
        &mut self,
        _pin: &EmbeddingModelPin,
        content: &str,
    ) -> Result<usize, IndexError> {
        Ok(content.split_whitespace().count().max(1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cosine(a: &[f32], b: &[f32]) -> f64 {
        a.iter()
            .zip(b)
            .map(|(x, y)| f64::from(*x) * f64::from(*y))
            .sum()
    }

    #[test]
    fn vectors_are_unit_length_deterministic_and_share_terms() {
        let provider = HashingEmbeddingProvider::new();
        let a = provider.vector_for("search_query: Shipping total");
        let b = provider.vector_for("search_document: shipping total!");
        let unrelated = provider.vector_for("carrier rates");
        assert_eq!(a.len(), 768);
        assert!((cosine(&a, &a) - 1.0).abs() < 1e-6);
        assert!(
            (cosine(&a, &b) - 1.0).abs() < 1e-6,
            "prefix and case are ignored"
        );
        assert!(cosine(&a, &unrelated) < 0.2);
        assert_eq!(a, provider.vector_for("search_query: Shipping total"));
    }

    #[test]
    fn the_digest_is_pinned_unless_overridden() {
        let mut pinned = HashingEmbeddingProvider::new();
        assert_eq!(
            pinned.check_model_digest().expect("digest"),
            pinned_embedding_model().manifest_sha256
        );
        let mut other = HashingEmbeddingProvider::with_digest("changed");
        assert_eq!(other.check_model_digest().expect("digest"), "changed");
        assert_eq!(
            WordTokenCounter
                .count_content_tokens(&pinned_embedding_model(), "a b c")
                .ok(),
            Some(3)
        );
    }
}
