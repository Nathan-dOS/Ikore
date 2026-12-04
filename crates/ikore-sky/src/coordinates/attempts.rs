use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use serde::{Deserialize, Serialize};

use crate::observatory::StarId;

use super::{
    CoordinateError, CoordinatesConfig, CoordinatesEventSink, FpAttemptOutcome, StarState,
};

#[derive(Default)]
struct Attempts {
    invalid: u32,
    quarantined: bool,
}

/// The `F8` count of one proposal item of a step, as saved in the pause state (`CO-R13`, `FD2`, `4-Q55`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FpAttemptRecord {
    pub proposal_key: String,
    pub invalid: u32,
    pub quarantined: bool,
}

static ATTEMPTS: LazyLock<Mutex<HashMap<(String, String), Attempts>>> =
    LazyLock::new(Mutex::default);

fn attempts() -> std::sync::MutexGuard<'static, HashMap<(String, String), Attempts>> {
    ATTEMPTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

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
        let mut attempts = attempts();
        match (attempts.get_mut(&key), &result) {
            // A quarantined item stays quarantined until the step ends, even when a later
            // proposal is valid: the event already went out (`4-Q56`).
            (Some(entry), _) if entry.quarantined => (entry.invalid, StarState::Quarantined, false),
            (entry, Ok(())) => (
                entry.map_or(0, |entry| entry.invalid),
                StarState::Unverified,
                false,
            ),
            (_, Err(_)) => {
                let entry = attempts.entry(key).or_default();
                entry.invalid = entry.invalid.saturating_add(1);
                entry.quarantined = entry.invalid >= config.fp_attempts;
                let state = if entry.quarantined {
                    StarState::Quarantined
                } else {
                    StarState::Unverified
                };
                (entry.invalid, state, entry.quarantined)
            }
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

/// The `F8` counts of a step, ordered by proposal key, for the pause state (`FD2`).
pub fn export_fp_attempts(execution_id: &str) -> Vec<FpAttemptRecord> {
    let mut records: Vec<FpAttemptRecord> = attempts()
        .iter()
        .filter(|((execution, _), _)| execution == execution_id)
        .map(|((_, key), entry)| FpAttemptRecord {
            proposal_key: key.clone(),
            invalid: entry.invalid,
            quarantined: entry.quarantined,
        })
        .collect();
    records.sort_by(|left, right| left.proposal_key.cmp(&right.proposal_key));
    records
}

/// Puts back the `F8` counts of a resumed step, replacing whatever the step had (`FD2`).
pub fn import_fp_attempts(execution_id: &str, records: &[FpAttemptRecord]) {
    let mut attempts = attempts();
    attempts.retain(|(execution, _), _| execution != execution_id);
    for record in records {
        attempts.insert(
            (execution_id.to_owned(), record.proposal_key.clone()),
            Attempts {
                invalid: record.invalid,
                quarantined: record.quarantined,
            },
        );
    }
}

/// Drops the `F8` counts of a step that ended or was cancelled (`FD2`, `E3`).
pub fn discard_fp_attempts(execution_id: &str) {
    attempts().retain(|(execution, _), _| execution != execution_id);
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

    #[test]
    fn a_valid_proposal_after_quarantine_stays_quarantined_until_the_step_ends() {
        let star = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned());
        let config = default_coordinates_config();
        let mut sink = Sink::default();
        for _ in 0..2 {
            record(
                "test-f8-sticky",
                &star,
                "item",
                Err(error(CoordinateErrorCode::FpNotFound)),
                &config,
                &mut sink,
            );
        }
        let fixed = record("test-f8-sticky", &star, "item", Ok(()), &config, &mut sink);
        assert_eq!(
            (fixed.attempts_used, fixed.state),
            (2, StarState::Quarantined)
        );
        assert_eq!(fixed.error, None);
        assert_eq!(sink.0.len(), 1, "the event is emitted once");

        let saved = export_fp_attempts("test-f8-sticky");
        assert_eq!(
            saved,
            vec![FpAttemptRecord {
                proposal_key: "item".to_owned(),
                invalid: 2,
                quarantined: true,
            }]
        );
        discard_fp_attempts("test-f8-sticky");
        assert!(export_fp_attempts("test-f8-sticky").is_empty());
        let fresh = record("test-f8-sticky", &star, "item", Ok(()), &config, &mut sink);
        assert_eq!(
            (fresh.attempts_used, fresh.state),
            (0, StarState::Unverified)
        );

        import_fp_attempts("test-f8-sticky", &saved);
        let restored = record("test-f8-sticky", &star, "item", Ok(()), &config, &mut sink);
        assert_eq!(
            restored.state,
            StarState::Quarantined,
            "the pause state comes back"
        );
        discard_fp_attempts("test-f8-sticky");
    }
}
