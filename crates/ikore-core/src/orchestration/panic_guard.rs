//! Turns a panic inside one execution into that execution's failure. A lane joins its tasks
//! and discards their result, so a panic used to leave the run `running` forever, holding its
//! reservation, and a panic in an inline lane took every lane down with it.

use std::future::Future;
use std::panic::AssertUnwindSafe;

use futures::FutureExt;

const PANIC_MESSAGE_CHARS: usize = 300;

/// Runs `work`; a panic comes back as a short, redacted reason.
pub(crate) async fn catching_panics<T>(work: impl Future<Output = T>) -> Result<T, String> {
    AssertUnwindSafe(work)
        .catch_unwind()
        .await
        .map_err(|panic| panic_reason(panic.as_ref()))
}

fn panic_reason(panic: &(dyn std::any::Any + Send)) -> String {
    let detail = panic
        .downcast_ref::<&str>()
        .map(|text| (*text).to_owned())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "no message".to_owned());
    let detail = crate::secret_redactor::redact_secrets(&detail)
        .map_or_else(|_| "message withheld".to_owned(), |redacted| redacted.text);
    let detail: String = detail.chars().take(PANIC_MESSAGE_CHARS).collect();
    format!("The execution task panicked: {detail}")
}

/// The same bounded reason for a blocking task that did not return.
pub(crate) fn join_reason(error: tokio::task::JoinError) -> String {
    match error.try_into_panic() {
        Ok(panic) => panic_reason(panic.as_ref()),
        Err(error) => error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_panic_becomes_a_bounded_reason_and_a_normal_result_passes_through() {
        assert_eq!(catching_panics(async { 7 }).await, Ok(7));
        let reason = catching_panics(async { panic!("{}", "x".repeat(1_000)) })
            .await
            .map(|_: ()| ())
            .expect_err("panic");
        assert!(reason.starts_with("The execution task panicked: xxx"));
        assert!(reason.chars().count() <= PANIC_MESSAGE_CHARS + 30);
    }
}
