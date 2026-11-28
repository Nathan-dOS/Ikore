use parcel_clearinghouse::claims::*;
#[test]
fn insured_award_worked_example() {
    let request = InsuredAward {
        evidence_cents: 60000,
        deductible: 1200,
        policy_cap: 50000,
    };
    assert_eq!(request.evaluate(), Ok(50000));
}

#[test]
fn insured_award_evidence_cents_lower_limit() {
    let request = InsuredAward {
        evidence_cents: 0,
        deductible: 1200,
        policy_cap: 50000,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn insured_award_evidence_cents_upper_limit() {
    let request = InsuredAward {
        evidence_cents: 1000000,
        deductible: 1200,
        policy_cap: 50000,
    };
    assert_eq!(request.evaluate(), Ok(50000));
}

#[test]
fn insured_award_evidence_cents_below_minimum() {
    let request = InsuredAward {
        evidence_cents: -1,
        deductible: 1200,
        policy_cap: 50000,
    };
    assert_eq!(
        request.evaluate(),
        Err(InsuredAwardError::EvidenceCentsOutsideRange)
    );
}

#[test]
fn insured_award_evidence_cents_above_maximum() {
    let request = InsuredAward {
        evidence_cents: 1000001,
        deductible: 1200,
        policy_cap: 50000,
    };
    assert_eq!(
        request.evaluate(),
        Err(InsuredAwardError::EvidenceCentsOutsideRange)
    );
}

#[test]
fn insured_award_deductible_lower_limit() {
    let request = InsuredAward {
        evidence_cents: 60000,
        deductible: 0,
        policy_cap: 50000,
    };
    assert_eq!(request.evaluate(), Ok(50000));
}

#[test]
fn insured_award_deductible_upper_limit() {
    let request = InsuredAward {
        evidence_cents: 60000,
        deductible: 100000,
        policy_cap: 50000,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn insured_award_deductible_below_minimum() {
    let request = InsuredAward {
        evidence_cents: 60000,
        deductible: -1,
        policy_cap: 50000,
    };
    assert_eq!(
        request.evaluate(),
        Err(InsuredAwardError::DeductibleOutsideRange)
    );
}

#[test]
fn insured_award_deductible_above_maximum() {
    let request = InsuredAward {
        evidence_cents: 60000,
        deductible: 100001,
        policy_cap: 50000,
    };
    assert_eq!(
        request.evaluate(),
        Err(InsuredAwardError::DeductibleOutsideRange)
    );
}

#[test]
fn insured_award_policy_cap_lower_limit() {
    let request = InsuredAward {
        evidence_cents: 60000,
        deductible: 1200,
        policy_cap: 1,
    };
    assert_eq!(request.evaluate(), Ok(1));
}

#[test]
fn insured_award_policy_cap_upper_limit() {
    let request = InsuredAward {
        evidence_cents: 60000,
        deductible: 1200,
        policy_cap: 2000000,
    };
    assert_eq!(request.evaluate(), Ok(58800));
}

#[test]
fn insured_award_policy_cap_below_minimum() {
    let request = InsuredAward {
        evidence_cents: 60000,
        deductible: 1200,
        policy_cap: 0,
    };
    assert_eq!(
        request.evaluate(),
        Err(InsuredAwardError::PolicyCapOutsideRange)
    );
}

#[test]
fn insured_award_policy_cap_above_maximum() {
    let request = InsuredAward {
        evidence_cents: 60000,
        deductible: 1200,
        policy_cap: 2000001,
    };
    assert_eq!(
        request.evaluate(),
        Err(InsuredAwardError::PolicyCapOutsideRange)
    );
}

#[test]
fn evidence_deadline_worked_example() {
    let request = EvidenceDeadline {
        incident_hour: 42,
        notice_hours: 24,
    };
    assert_eq!(request.evaluate(), Ok(66));
}

#[test]
fn evidence_deadline_incident_hour_lower_limit() {
    let request = EvidenceDeadline {
        incident_hour: 0,
        notice_hours: 24,
    };
    assert_eq!(request.evaluate(), Ok(24));
}

#[test]
fn evidence_deadline_incident_hour_upper_limit() {
    let request = EvidenceDeadline {
        incident_hour: 8760,
        notice_hours: 24,
    };
    assert_eq!(request.evaluate(), Ok(8784));
}

#[test]
fn evidence_deadline_incident_hour_below_minimum() {
    let request = EvidenceDeadline {
        incident_hour: -1,
        notice_hours: 24,
    };
    assert_eq!(
        request.evaluate(),
        Err(EvidenceDeadlineError::IncidentHourOutsideRange)
    );
}

#[test]
fn evidence_deadline_incident_hour_above_maximum() {
    let request = EvidenceDeadline {
        incident_hour: 8761,
        notice_hours: 24,
    };
    assert_eq!(
        request.evaluate(),
        Err(EvidenceDeadlineError::IncidentHourOutsideRange)
    );
}

#[test]
fn evidence_deadline_notice_hours_lower_limit() {
    let request = EvidenceDeadline {
        incident_hour: 42,
        notice_hours: 6,
    };
    assert_eq!(request.evaluate(), Ok(48));
}

#[test]
fn evidence_deadline_notice_hours_upper_limit() {
    let request = EvidenceDeadline {
        incident_hour: 42,
        notice_hours: 168,
    };
    assert_eq!(request.evaluate(), Ok(210));
}

#[test]
fn evidence_deadline_notice_hours_below_minimum() {
    let request = EvidenceDeadline {
        incident_hour: 42,
        notice_hours: 5,
    };
    assert_eq!(
        request.evaluate(),
        Err(EvidenceDeadlineError::NoticeHoursOutsideRange)
    );
}

#[test]
fn evidence_deadline_notice_hours_above_maximum() {
    let request = EvidenceDeadline {
        incident_hour: 42,
        notice_hours: 169,
    };
    assert_eq!(
        request.evaluate(),
        Err(EvidenceDeadlineError::NoticeHoursOutsideRange)
    );
}

#[test]
fn salvage_credit_worked_example() {
    let request = SalvageCredit {
        gross_award: 8000,
        recovered_value: 300,
    };
    assert_eq!(request.evaluate(), Ok(7700));
}

#[test]
fn salvage_credit_gross_award_lower_limit() {
    let request = SalvageCredit {
        gross_award: 0,
        recovered_value: 300,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn salvage_credit_gross_award_upper_limit() {
    let request = SalvageCredit {
        gross_award: 1500000,
        recovered_value: 300,
    };
    assert_eq!(request.evaluate(), Ok(1499700));
}

#[test]
fn salvage_credit_gross_award_below_minimum() {
    let request = SalvageCredit {
        gross_award: -1,
        recovered_value: 300,
    };
    assert_eq!(
        request.evaluate(),
        Err(SalvageCreditError::GrossAwardOutsideRange)
    );
}

#[test]
fn salvage_credit_gross_award_above_maximum() {
    let request = SalvageCredit {
        gross_award: 1500001,
        recovered_value: 300,
    };
    assert_eq!(
        request.evaluate(),
        Err(SalvageCreditError::GrossAwardOutsideRange)
    );
}

#[test]
fn salvage_credit_recovered_value_lower_limit() {
    let request = SalvageCredit {
        gross_award: 8000,
        recovered_value: 0,
    };
    assert_eq!(request.evaluate(), Ok(8000));
}

#[test]
fn salvage_credit_recovered_value_upper_limit() {
    let request = SalvageCredit {
        gross_award: 8000,
        recovered_value: 500000,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn salvage_credit_recovered_value_below_minimum() {
    let request = SalvageCredit {
        gross_award: 8000,
        recovered_value: -1,
    };
    assert_eq!(
        request.evaluate(),
        Err(SalvageCreditError::RecoveredValueOutsideRange)
    );
}

#[test]
fn salvage_credit_recovered_value_above_maximum() {
    let request = SalvageCredit {
        gross_award: 8000,
        recovered_value: 500001,
    };
    assert_eq!(
        request.evaluate(),
        Err(SalvageCreditError::RecoveredValueOutsideRange)
    );
}

#[test]
fn photo_quota_worked_example() {
    let request = PhotoQuota {
        faces: 6,
        extra_angles: 4,
    };
    assert_eq!(request.evaluate(), Ok(16));
}

#[test]
fn photo_quota_faces_lower_limit() {
    let request = PhotoQuota {
        faces: 1,
        extra_angles: 4,
    };
    assert_eq!(request.evaluate(), Ok(6));
}

#[test]
fn photo_quota_faces_upper_limit() {
    let request = PhotoQuota {
        faces: 12,
        extra_angles: 4,
    };
    assert_eq!(request.evaluate(), Ok(28));
}

#[test]
fn photo_quota_faces_below_minimum() {
    let request = PhotoQuota {
        faces: 0,
        extra_angles: 4,
    };
    assert_eq!(request.evaluate(), Err(PhotoQuotaError::FacesOutsideRange));
}

#[test]
fn photo_quota_faces_above_maximum() {
    let request = PhotoQuota {
        faces: 13,
        extra_angles: 4,
    };
    assert_eq!(request.evaluate(), Err(PhotoQuotaError::FacesOutsideRange));
}

#[test]
fn photo_quota_extra_angles_lower_limit() {
    let request = PhotoQuota {
        faces: 6,
        extra_angles: 0,
    };
    assert_eq!(request.evaluate(), Ok(12));
}

#[test]
fn photo_quota_extra_angles_upper_limit() {
    let request = PhotoQuota {
        faces: 6,
        extra_angles: 20,
    };
    assert_eq!(request.evaluate(), Ok(32));
}

#[test]
fn photo_quota_extra_angles_below_minimum() {
    let request = PhotoQuota {
        faces: 6,
        extra_angles: -1,
    };
    assert_eq!(
        request.evaluate(),
        Err(PhotoQuotaError::ExtraAnglesOutsideRange)
    );
}

#[test]
fn photo_quota_extra_angles_above_maximum() {
    let request = PhotoQuota {
        faces: 6,
        extra_angles: 21,
    };
    assert_eq!(
        request.evaluate(),
        Err(PhotoQuotaError::ExtraAnglesOutsideRange)
    );
}

#[test]
fn review_priority_worked_example() {
    let request = ReviewPriority {
        severity: 3,
        age_days: 9,
        disputed: 1,
    };
    assert_eq!(request.evaluate(), Ok(139));
}

#[test]
fn review_priority_severity_lower_limit() {
    let request = ReviewPriority {
        severity: 0,
        age_days: 9,
        disputed: 1,
    };
    assert_eq!(request.evaluate(), Ok(19));
}

#[test]
fn review_priority_severity_upper_limit() {
    let request = ReviewPriority {
        severity: 5,
        age_days: 9,
        disputed: 1,
    };
    assert_eq!(request.evaluate(), Ok(219));
}

#[test]
fn review_priority_severity_below_minimum() {
    let request = ReviewPriority {
        severity: -1,
        age_days: 9,
        disputed: 1,
    };
    assert_eq!(
        request.evaluate(),
        Err(ReviewPriorityError::SeverityOutsideRange)
    );
}

#[test]
fn review_priority_severity_above_maximum() {
    let request = ReviewPriority {
        severity: 6,
        age_days: 9,
        disputed: 1,
    };
    assert_eq!(
        request.evaluate(),
        Err(ReviewPriorityError::SeverityOutsideRange)
    );
}

#[test]
fn review_priority_age_days_lower_limit() {
    let request = ReviewPriority {
        severity: 3,
        age_days: 0,
        disputed: 1,
    };
    assert_eq!(request.evaluate(), Ok(130));
}

#[test]
fn review_priority_age_days_upper_limit() {
    let request = ReviewPriority {
        severity: 3,
        age_days: 90,
        disputed: 1,
    };
    assert_eq!(request.evaluate(), Ok(140));
}

#[test]
fn review_priority_age_days_below_minimum() {
    let request = ReviewPriority {
        severity: 3,
        age_days: -1,
        disputed: 1,
    };
    assert_eq!(
        request.evaluate(),
        Err(ReviewPriorityError::AgeDaysOutsideRange)
    );
}

#[test]
fn review_priority_age_days_above_maximum() {
    let request = ReviewPriority {
        severity: 3,
        age_days: 91,
        disputed: 1,
    };
    assert_eq!(
        request.evaluate(),
        Err(ReviewPriorityError::AgeDaysOutsideRange)
    );
}

#[test]
fn review_priority_disputed_lower_limit() {
    let request = ReviewPriority {
        severity: 3,
        age_days: 9,
        disputed: 0,
    };
    assert_eq!(request.evaluate(), Ok(129));
}

#[test]
fn review_priority_disputed_upper_limit() {
    let request = ReviewPriority {
        severity: 3,
        age_days: 9,
        disputed: 1,
    };
    assert_eq!(request.evaluate(), Ok(139));
}

#[test]
fn review_priority_disputed_below_minimum() {
    let request = ReviewPriority {
        severity: 3,
        age_days: 9,
        disputed: -1,
    };
    assert_eq!(
        request.evaluate(),
        Err(ReviewPriorityError::DisputedOutsideRange)
    );
}

#[test]
fn review_priority_disputed_above_maximum() {
    let request = ReviewPriority {
        severity: 3,
        age_days: 9,
        disputed: 2,
    };
    assert_eq!(
        request.evaluate(),
        Err(ReviewPriorityError::DisputedOutsideRange)
    );
}
