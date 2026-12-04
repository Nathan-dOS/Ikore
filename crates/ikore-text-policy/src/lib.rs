//! Shared English output policy, secret redaction, and sensitive paths.

use std::ops::Range;

pub mod agent_output_language;
pub mod secret_redactor;
pub mod sensitive_paths;

/// Lowercase hexadecimal of a digest. `sha2` 0.11 digests no longer implement `LowerHex`.
pub fn lower_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

/// Projects `system` and `user` prompts while exempting caller-specified byte ranges
/// from redaction.
///
/// The returned [`secret_redactor::PreparedModelInput`] is only an unsealed projection,
/// not an authority or dispatch proof: only the host (`ikore-core`) seals a proof
/// accepted by `ikore-terminal`.
pub fn project_model_input(
    system: &str,
    user: &str,
    identity: &str,
    system_ranges: &[Range<usize>],
    user_ranges: &[Range<usize>],
) -> Result<secret_redactor::PreparedModelInput, String> {
    secret_redactor::PreparedModelInput::with_authorized_ranges(
        system,
        user,
        identity,
        system_ranges,
        user_ranges,
    )
}
