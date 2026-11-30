/// The event journal indexes each observation under the zero-based time bucket containing its timestamp.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EpochBucket {
    pub unix_seconds: i64,
    pub width_seconds: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EpochBucketError {
    UnixSecondsOutsideRange,
    WidthSecondsOutsideRange,
}

impl EpochBucket {
    pub fn evaluate(self) -> Result<i64, EpochBucketError> {
        let Self {
            unix_seconds,
            width_seconds,
        } = self;
        if !(0..=2000000000).contains(&unix_seconds) {
            return Err(EpochBucketError::UnixSecondsOutsideRange);
        }
        if !(5..=3600).contains(&width_seconds) {
            return Err(EpochBucketError::WidthSecondsOutsideRange);
        }
        Ok(unix_seconds / width_seconds)
    }
}

/// An out-of-order scan contributes no positive elapsed time to the gap counter between adjacent observations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GapSeconds {
    pub new_tick: i64,
    pub old_tick: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GapSecondsError {
    NewTickOutsideRange,
    OldTickOutsideRange,
}

impl GapSeconds {
    pub fn evaluate(self) -> Result<i64, GapSecondsError> {
        let Self { new_tick, old_tick } = self;
        if !(0..=86400).contains(&new_tick) {
            return Err(GapSecondsError::NewTickOutsideRange);
        }
        if !(0..=86400).contains(&old_tick) {
            return Err(GapSecondsError::OldTickOutsideRange);
        }
        Ok(std::cmp::max(0, new_tick - old_tick))
    }
}

/// The reconciliation cursor trails the newest event by the accepted lateness window and cannot precede the origin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Watermark {
    pub newest_minute: i64,
    pub lateness: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatermarkError {
    NewestMinuteOutsideRange,
    LatenessOutsideRange,
}

impl Watermark {
    pub fn evaluate(self) -> Result<i64, WatermarkError> {
        let Self {
            newest_minute,
            lateness,
        } = self;
        if !(0..=525600).contains(&newest_minute) {
            return Err(WatermarkError::NewestMinuteOutsideRange);
        }
        if !(0..=120).contains(&lateness) {
            return Err(WatermarkError::LatenessOutsideRange);
        }
        Ok(std::cmp::max(0, newest_minute - lateness))
    }
}

/// A scan ordinal starts at one while pages start at zero, so the last event in a full page stays on that page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SequencePage {
    pub ordinal: i64,
    pub page_size: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SequencePageError {
    OrdinalOutsideRange,
    PageSizeOutsideRange,
}

impl SequencePage {
    pub fn evaluate(self) -> Result<i64, SequencePageError> {
        let Self { ordinal, page_size } = self;
        if !(1..=200000).contains(&ordinal) {
            return Err(SequencePageError::OrdinalOutsideRange);
        }
        if !(8..=128).contains(&page_size) {
            return Err(SequencePageError::PageSizeOutsideRange);
        }
        Ok((ordinal - 1) / page_size)
    }
}

/// The scan archive reserves one slot for every sampling interval across the entire configured retention period.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetentionSlots {
    pub days_kept: i64,
    pub samples_daily: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetentionSlotsError {
    DaysKeptOutsideRange,
    SamplesDailyOutsideRange,
}

impl RetentionSlots {
    pub fn evaluate(self) -> Result<i64, RetentionSlotsError> {
        let Self {
            days_kept,
            samples_daily,
        } = self;
        if !(1..=60).contains(&days_kept) {
            return Err(RetentionSlotsError::DaysKeptOutsideRange);
        }
        if !(1..=288).contains(&samples_daily) {
            return Err(RetentionSlotsError::SamplesDailyOutsideRange);
        }
        Ok(days_kept * samples_daily)
    }
}

use crate::delivery::Handover;
use std::collections::BTreeMap;

#[derive(Default)]
pub struct JourneyLog {
    timeline: BTreeMap<String, BTreeMap<(i64, u8), String>>,
}

impl JourneyLog {
    pub fn record(&mut self, event: &Handover) -> bool {
        let (reference, minute, rank, message) = match event {
            Handover::Signed {
                reference,
                minute,
                recipient,
            } => (reference, *minute, 1, format!("signed by {recipient}")),
            Handover::Missed {
                reference,
                minute,
                next_visit,
            } => (reference, *minute, 0, format!("retry at {next_visit}")),
        };
        let history = self.timeline.entry(reference.clone()).or_default();
        match history.entry((minute, rank)) {
            std::collections::btree_map::Entry::Occupied(_) => false,
            std::collections::btree_map::Entry::Vacant(slot) => {
                slot.insert(message);
                true
            }
        }
    }

    pub fn status_as_of(&self, reference: &str, minute: i64) -> Option<&str> {
        self.timeline
            .get(reference)?
            .range(..=(minute, u8::MAX))
            .next_back()
            .map(|(_, text)| text.as_str())
    }

    pub fn first_signature(&self, reference: &str) -> Option<i64> {
        self.timeline
            .get(reference)?
            .keys()
            .find_map(|(minute, rank)| (*rank == 1).then_some(*minute))
    }
}

#[test]
fn replay_preserves_time_order_and_signature_precedence() {
    let mut log = JourneyLog::default();
    let signed = Handover::Signed {
        reference: "Z".into(),
        minute: 20,
        recipient: "Ari".into(),
    };
    assert!(log.record(&signed));
    assert!(!log.record(&signed));
    log.record(&Handover::Missed {
        reference: "Z".into(),
        minute: 12,
        next_visit: 20,
    });
    assert_eq!(log.status_as_of("Z", 15), Some("retry at 20"));
    assert_eq!(log.status_as_of("Z", 20), Some("signed by Ari"));
}
