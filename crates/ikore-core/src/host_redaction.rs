//! Host facade over `ikore_text_policy::secret_redactor` that seals [`PreparedModelInput`] in `ikore-core`.

use std::ops::Range;

pub use ikore_text_policy::secret_redactor::{
    AuthorizedSpan, ContextRedaction, MAX_REDACTION_SPANS, MAX_SANITIZATION_BYTES, OMITTED_CONTENT,
    RedactionResult, RedactionSpan, SANITIZATION_POLICY_VERSION, SecretRedactor,
    contains_redaction_marker, detect_secret_spans, introduces_redaction_marker, redact_context,
    redact_secrets, render_redacted_range, text_sha256,
};

/// Host-sealed proof of input preparation. `Debug` intentionally excludes the model's text.
#[derive(Clone)]
pub struct PreparedModelInput(ikore_text_policy::secret_redactor::PreparedModelInput);

impl std::fmt::Debug for PreparedModelInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(&self.0, f)
    }
}

impl PreparedModelInput {
    pub fn new(system: &str, user: &str) -> Result<Self, String> {
        ikore_text_policy::secret_redactor::PreparedModelInput::new(system, user).map(Self)
    }

    pub(crate) fn with_authorized_ranges(
        system: &str,
        user: &str,
        identity: &str,
        system_ranges: &[Range<usize>],
        user_ranges: &[Range<usize>],
    ) -> Result<Self, String> {
        ikore_text_policy::project_model_input(system, user, identity, system_ranges, user_ranges)
            .map(Self)
    }

    pub fn system_prompt(&self) -> &str {
        self.0.system_prompt()
    }

    pub fn user_prompt(&self) -> &str {
        self.0.user_prompt()
    }

    pub fn policy_identity(&self) -> &str {
        self.0.policy_identity()
    }

    pub fn redaction_count(&self) -> u64 {
        self.0.redaction_count()
    }

    pub fn categories(&self) -> &[String] {
        self.0.categories()
    }

    pub fn original_bytes(&self) -> usize {
        self.0.original_bytes()
    }

    pub fn matches(&self, system: &str, user: &str) -> bool {
        self.0.matches(system, user)
    }

    pub fn verify(&self) -> Result<(), String> {
        self.0.verify()
    }

    pub fn verify_matches(&self, system: &str, user: &str) -> Result<(), String> {
        self.0.verify_matches(system, user)
    }
}
