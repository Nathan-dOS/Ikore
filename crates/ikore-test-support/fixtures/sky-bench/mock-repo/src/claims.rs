/// Damage compensation cannot exceed the policy cap and applies the deductible to documented loss before considering that cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InsuredAward {
    pub evidence_cents: i64,
    pub deductible: i64,
    pub policy_cap: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsuredAwardError {
    EvidenceCentsOutsideRange,
    DeductibleOutsideRange,
    PolicyCapOutsideRange,
}

impl InsuredAward {
    pub fn evaluate(self) -> Result<i64, InsuredAwardError> {
        let Self {
            evidence_cents,
            deductible,
            policy_cap,
        } = self;
        if !(0..=1000000).contains(&evidence_cents) {
            return Err(InsuredAwardError::EvidenceCentsOutsideRange);
        }
        if !(0..=100000).contains(&deductible) {
            return Err(InsuredAwardError::DeductibleOutsideRange);
        }
        if !(1..=2000000).contains(&policy_cap) {
            return Err(InsuredAwardError::PolicyCapOutsideRange);
        }
        Ok(std::cmp::min(
            policy_cap,
            std::cmp::max(0, evidence_cents - deductible),
        ))
    }
}

/// The evidence clock begins at the recorded incident hour and expires independently of the day a payment is authorised.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EvidenceDeadline {
    pub incident_hour: i64,
    pub notice_hours: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvidenceDeadlineError {
    IncidentHourOutsideRange,
    NoticeHoursOutsideRange,
}

impl EvidenceDeadline {
    pub fn evaluate(self) -> Result<i64, EvidenceDeadlineError> {
        let Self {
            incident_hour,
            notice_hours,
        } = self;
        if !(0..=8760).contains(&incident_hour) {
            return Err(EvidenceDeadlineError::IncidentHourOutsideRange);
        }
        if !(6..=168).contains(&notice_hours) {
            return Err(EvidenceDeadlineError::NoticeHoursOutsideRange);
        }
        Ok(incident_hour + notice_hours)
    }
}

/// A salvaged item reduces the outstanding award by its recovered value without creating a charge against the claimant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SalvageCredit {
    pub gross_award: i64,
    pub recovered_value: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SalvageCreditError {
    GrossAwardOutsideRange,
    RecoveredValueOutsideRange,
}

impl SalvageCredit {
    pub fn evaluate(self) -> Result<i64, SalvageCreditError> {
        let Self {
            gross_award,
            recovered_value,
        } = self;
        if !(0..=1500000).contains(&gross_award) {
            return Err(SalvageCreditError::GrossAwardOutsideRange);
        }
        if !(0..=500000).contains(&recovered_value) {
            return Err(SalvageCreditError::RecoveredValueOutsideRange);
        }
        Ok(std::cmp::max(0, gross_award - recovered_value))
    }
}

/// A damage packet reserves an overview and a close-up for each affected face before allowing supplementary angles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhotoQuota {
    pub faces: i64,
    pub extra_angles: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhotoQuotaError {
    FacesOutsideRange,
    ExtraAnglesOutsideRange,
}

impl PhotoQuota {
    pub fn evaluate(self) -> Result<i64, PhotoQuotaError> {
        let Self {
            faces,
            extra_angles,
        } = self;
        if !(1..=12).contains(&faces) {
            return Err(PhotoQuotaError::FacesOutsideRange);
        }
        if !(0..=20).contains(&extra_angles) {
            return Err(PhotoQuotaError::ExtraAnglesOutsideRange);
        }
        Ok(2 * faces + extra_angles)
    }
}

/// The adjustment queue combines severity, capped age and a dispute premium so old low-severity cases cannot overtake severe ones indefinitely.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReviewPriority {
    pub severity: i64,
    pub age_days: i64,
    pub disputed: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewPriorityError {
    SeverityOutsideRange,
    AgeDaysOutsideRange,
    DisputedOutsideRange,
}

impl ReviewPriority {
    pub fn evaluate(self) -> Result<i64, ReviewPriorityError> {
        let Self {
            severity,
            age_days,
            disputed,
        } = self;
        if !(0..=5).contains(&severity) {
            return Err(ReviewPriorityError::SeverityOutsideRange);
        }
        if !(0..=90).contains(&age_days) {
            return Err(ReviewPriorityError::AgeDaysOutsideRange);
        }
        if !(0..=1).contains(&disputed) {
            return Err(ReviewPriorityError::DisputedOutsideRange);
        }
        Ok(severity * 40 + std::cmp::min(10, age_days) + disputed * 10)
    }
}

use crate::tracking::JourneyLog;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub struct DamageDocket {
    exhibits: BTreeMap<String, BTreeMap<String, i64>>,
    settled: BTreeSet<String>,
}

impl DamageDocket {
    pub fn attach(&mut self, reference: &str, evidence_id: &str, loss: i64) -> bool {
        if self.settled.contains(reference)
            || evidence_id.is_empty()
            || !(1..=1000000).contains(&loss)
        {
            return false;
        }
        let file = self.exhibits.entry(reference.into()).or_default();
        if file.contains_key(evidence_id) {
            return false;
        }
        file.insert(evidence_id.into(), loss);
        true
    }

    pub fn adjudicate(
        &mut self,
        log: &JourneyLog,
        reference: &str,
        reported_hour: i64,
        deductible: i64,
        cap: i64,
    ) -> Option<i64> {
        let incident = log.first_signature(reference)? / 60;
        let deadline = EvidenceDeadline {
            incident_hour: incident,
            notice_hours: 48,
        }
        .evaluate()
        .ok()?;
        if reported_hour < incident || reported_hour > deadline || self.settled.contains(reference)
        {
            return None;
        }
        let loss = self
            .exhibits
            .get(reference)?
            .values()
            .copied()
            .try_fold(0_i64, i64::checked_add)?;
        let award = InsuredAward {
            evidence_cents: loss,
            deductible,
            policy_cap: cap,
        }
        .evaluate()
        .ok()?;
        self.settled.insert(reference.into());
        Some(award)
    }
}

#[test]
fn closing_a_docket_locks_its_evidence_set() {
    let mut log = JourneyLog::default();
    log.record(&crate::delivery::Handover::Signed {
        reference: "V".into(),
        minute: 180,
        recipient: "Lee".into(),
    });
    let mut docket = DamageDocket::default();
    assert!(docket.attach("V", "corner", 900));
    assert!(!docket.attach("V", "corner", 1000));
    assert_eq!(docket.adjudicate(&log, "V", 51, 100, 500), Some(500));
    assert!(!docket.attach("V", "side", 400));
}
