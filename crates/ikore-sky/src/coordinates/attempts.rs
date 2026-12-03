use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use crate::observatory::StarId;

use super::{
    CoordinateError, CoordinatesConfig, CoordinatesEventSink, FpAttemptOutcome, StarState,
};

#[derive(Default)]
struct Attempts {
    invalid: u32,
    quarantined: bool,
}

static ATTEMPTS: LazyLock<Mutex<HashMap<(String, String), Attempts>>> =
    LazyLock::new(Mutex::default);

pub(super) fn record(
    execution_id: &str,
    star_id: &StarId,
    proposal_key: &str,
    result: Result<(), CoordinateError>,
    config: &CoordinatesConfig,
    sink: &mut dyn CoordinatesEventSink,
) -> FpAttemptOutcome {
    let key = (execution_id.to_owned(), proposal_key.to_owned());
    let (attempts_used, state, transitioned) = {
        let mut attempts = ATTEMPTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if result.is_ok() {
            (
                attempts.get(&key).map_or(0, |entry| entry.invalid),
                StarState::Unverified,
                false,
            )
        } else {
            let entry = attempts.entry(key).or_default();
            let already_quarantined = entry.quarantined;
            if !already_quarantined {
                entry.invalid = entry.invalid.saturating_add(1);
                entry.quarantined = entry.invalid >= config.fp_attempts;
            }
            let state = if entry.quarantined {
                StarState::Quarantined
            } else {
                StarState::Unverified
            };
            (
                entry.invalid,
                state,
                entry.quarantined && !already_quarantined,
            )
        }
    };
    if transitioned {
        sink.emit_star_quarantined(star_id, execution_id);
    }
    FpAttemptOutcome {
        attempts_used,
        state,
        error: result.err().map(|failure| super::error(failure.code)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coordinates::{CoordinateErrorCode, default_coordinates_config, error};

    #[derive(Default)]
    struct Sink(Vec<String>);

    impl CoordinatesEventSink for Sink {
        fn emit_user_alert(&mut self, _: &str) {
            panic!("validation should not emit an alert");
        }

        fn emit_star_quarantined(&mut self, _: &StarId, execution_id: &str) {
            self.0.push(execution_id.to_owned());
        }
    }

    #[test]
    fn success_does_not_consume_a_retry_and_quarantine_is_emitted_once_per_item() {
        let star = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned());
        let config = default_coordinates_config();
        let mut sink = Sink::default();
        let invalid = || Err(error(CoordinateErrorCode::FpNotUnique));
        let first = record(
            "test-f8-execution-a",
            &star,
            "item",
            invalid(),
            &config,
            &mut sink,
        );
        assert_eq!(
            (first.attempts_used, first.state),
            (1, StarState::Unverified)
        );
        let success = record(
            "test-f8-execution-a",
            &star,
            "item",
            Ok(()),
            &config,
            &mut sink,
        );
        assert_eq!(
            (success.attempts_used, success.state),
            (1, StarState::Unverified)
        );
        for _ in 0..2 {
            let result = record(
                "test-f8-execution-a",
                &star,
                "item",
                invalid(),
                &config,
                &mut sink,
            );
            assert_eq!(
                (result.attempts_used, result.state),
                (2, StarState::Quarantined)
            );
        }
        let independent = record(
            "test-f8-execution-b",
            &star,
            "item",
            invalid(),
            &config,
            &mut sink,
        );
        assert_eq!(
            (independent.attempts_used, independent.state),
            (1, StarState::Unverified)
        );
        assert_eq!(sink.0, ["test-f8-execution-a"]);
    }
}
