use parcel_clearinghouse::customs::*;
#[test]
fn assess_duty_worked_example() {
    let request = AssessDuty {
        declared_cents: 15000,
        exemption_cents: 5000,
        basis_points: 750,
    };
    assert_eq!(request.evaluate(), Ok(750));
}

#[test]
fn assess_duty_declared_cents_lower_limit() {
    let request = AssessDuty {
        declared_cents: 0,
        exemption_cents: 5000,
        basis_points: 750,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn assess_duty_declared_cents_upper_limit() {
    let request = AssessDuty {
        declared_cents: 5000000,
        exemption_cents: 5000,
        basis_points: 750,
    };
    assert_eq!(request.evaluate(), Ok(374625));
}

#[test]
fn assess_duty_declared_cents_below_minimum() {
    let request = AssessDuty {
        declared_cents: -1,
        exemption_cents: 5000,
        basis_points: 750,
    };
    assert_eq!(
        request.evaluate(),
        Err(AssessDutyError::DeclaredCentsOutsideRange)
    );
}

#[test]
fn assess_duty_declared_cents_above_maximum() {
    let request = AssessDuty {
        declared_cents: 5000001,
        exemption_cents: 5000,
        basis_points: 750,
    };
    assert_eq!(
        request.evaluate(),
        Err(AssessDutyError::DeclaredCentsOutsideRange)
    );
}

#[test]
fn assess_duty_exemption_cents_lower_limit() {
    let request = AssessDuty {
        declared_cents: 15000,
        exemption_cents: 0,
        basis_points: 750,
    };
    assert_eq!(request.evaluate(), Ok(1125));
}

#[test]
fn assess_duty_exemption_cents_upper_limit() {
    let request = AssessDuty {
        declared_cents: 15000,
        exemption_cents: 50000,
        basis_points: 750,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn assess_duty_exemption_cents_below_minimum() {
    let request = AssessDuty {
        declared_cents: 15000,
        exemption_cents: -1,
        basis_points: 750,
    };
    assert_eq!(
        request.evaluate(),
        Err(AssessDutyError::ExemptionCentsOutsideRange)
    );
}

#[test]
fn assess_duty_exemption_cents_above_maximum() {
    let request = AssessDuty {
        declared_cents: 15000,
        exemption_cents: 50001,
        basis_points: 750,
    };
    assert_eq!(
        request.evaluate(),
        Err(AssessDutyError::ExemptionCentsOutsideRange)
    );
}

#[test]
fn assess_duty_basis_points_lower_limit() {
    let request = AssessDuty {
        declared_cents: 15000,
        exemption_cents: 5000,
        basis_points: 0,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn assess_duty_basis_points_upper_limit() {
    let request = AssessDuty {
        declared_cents: 15000,
        exemption_cents: 5000,
        basis_points: 4000,
    };
    assert_eq!(request.evaluate(), Ok(4000));
}

#[test]
fn assess_duty_basis_points_below_minimum() {
    let request = AssessDuty {
        declared_cents: 15000,
        exemption_cents: 5000,
        basis_points: -1,
    };
    assert_eq!(
        request.evaluate(),
        Err(AssessDutyError::BasisPointsOutsideRange)
    );
}

#[test]
fn assess_duty_basis_points_above_maximum() {
    let request = AssessDuty {
        declared_cents: 15000,
        exemption_cents: 5000,
        basis_points: 4001,
    };
    assert_eq!(
        request.evaluate(),
        Err(AssessDutyError::BasisPointsOutsideRange)
    );
}

#[test]
fn form_pages_worked_example() {
    let request = FormPages {
        line_items: 25,
        annex_size: 10,
    };
    assert_eq!(request.evaluate(), Ok(4));
}

#[test]
fn form_pages_line_items_lower_limit() {
    let request = FormPages {
        line_items: 1,
        annex_size: 10,
    };
    assert_eq!(request.evaluate(), Ok(2));
}

#[test]
fn form_pages_line_items_upper_limit() {
    let request = FormPages {
        line_items: 999,
        annex_size: 10,
    };
    assert_eq!(request.evaluate(), Ok(101));
}

#[test]
fn form_pages_line_items_below_minimum() {
    let request = FormPages {
        line_items: 0,
        annex_size: 10,
    };
    assert_eq!(
        request.evaluate(),
        Err(FormPagesError::LineItemsOutsideRange)
    );
}

#[test]
fn form_pages_line_items_above_maximum() {
    let request = FormPages {
        line_items: 1000,
        annex_size: 10,
    };
    assert_eq!(
        request.evaluate(),
        Err(FormPagesError::LineItemsOutsideRange)
    );
}

#[test]
fn form_pages_annex_size_lower_limit() {
    let request = FormPages {
        line_items: 25,
        annex_size: 4,
    };
    assert_eq!(request.evaluate(), Ok(8));
}

#[test]
fn form_pages_annex_size_upper_limit() {
    let request = FormPages {
        line_items: 25,
        annex_size: 40,
    };
    assert_eq!(request.evaluate(), Ok(2));
}

#[test]
fn form_pages_annex_size_below_minimum() {
    let request = FormPages {
        line_items: 25,
        annex_size: 3,
    };
    assert_eq!(
        request.evaluate(),
        Err(FormPagesError::AnnexSizeOutsideRange)
    );
}

#[test]
fn form_pages_annex_size_above_maximum() {
    let request = FormPages {
        line_items: 25,
        annex_size: 41,
    };
    assert_eq!(
        request.evaluate(),
        Err(FormPagesError::AnnexSizeOutsideRange)
    );
}

#[test]
fn bond_margin_worked_example() {
    let request = BondMargin {
        guarantee: 10000,
        assessed: 9000,
    };
    assert_eq!(request.evaluate(), Ok(1000));
}

#[test]
fn bond_margin_guarantee_lower_limit() {
    let request = BondMargin {
        guarantee: 0,
        assessed: 9000,
    };
    assert_eq!(request.evaluate(), Ok(-9000));
}

#[test]
fn bond_margin_guarantee_upper_limit() {
    let request = BondMargin {
        guarantee: 900000,
        assessed: 9000,
    };
    assert_eq!(request.evaluate(), Ok(891000));
}

#[test]
fn bond_margin_guarantee_below_minimum() {
    let request = BondMargin {
        guarantee: -1,
        assessed: 9000,
    };
    assert_eq!(
        request.evaluate(),
        Err(BondMarginError::GuaranteeOutsideRange)
    );
}

#[test]
fn bond_margin_guarantee_above_maximum() {
    let request = BondMargin {
        guarantee: 900001,
        assessed: 9000,
    };
    assert_eq!(
        request.evaluate(),
        Err(BondMarginError::GuaranteeOutsideRange)
    );
}

#[test]
fn bond_margin_assessed_lower_limit() {
    let request = BondMargin {
        guarantee: 10000,
        assessed: 0,
    };
    assert_eq!(request.evaluate(), Ok(10000));
}

#[test]
fn bond_margin_assessed_upper_limit() {
    let request = BondMargin {
        guarantee: 10000,
        assessed: 900000,
    };
    assert_eq!(request.evaluate(), Ok(-890000));
}

#[test]
fn bond_margin_assessed_below_minimum() {
    let request = BondMargin {
        guarantee: 10000,
        assessed: -1,
    };
    assert_eq!(
        request.evaluate(),
        Err(BondMarginError::AssessedOutsideRange)
    );
}

#[test]
fn bond_margin_assessed_above_maximum() {
    let request = BondMargin {
        guarantee: 10000,
        assessed: 900001,
    };
    assert_eq!(
        request.evaluate(),
        Err(BondMarginError::AssessedOutsideRange)
    );
}

#[test]
fn sample_stride_worked_example() {
    let request = SampleStride {
        entries: 203,
        inspections: 20,
    };
    assert_eq!(request.evaluate(), Ok(10));
}

#[test]
fn sample_stride_entries_lower_limit() {
    let request = SampleStride {
        entries: 1,
        inspections: 20,
    };
    assert_eq!(request.evaluate(), Ok(1));
}

#[test]
fn sample_stride_entries_upper_limit() {
    let request = SampleStride {
        entries: 5000,
        inspections: 20,
    };
    assert_eq!(request.evaluate(), Ok(250));
}

#[test]
fn sample_stride_entries_below_minimum() {
    let request = SampleStride {
        entries: 0,
        inspections: 20,
    };
    assert_eq!(
        request.evaluate(),
        Err(SampleStrideError::EntriesOutsideRange)
    );
}

#[test]
fn sample_stride_entries_above_maximum() {
    let request = SampleStride {
        entries: 5001,
        inspections: 20,
    };
    assert_eq!(
        request.evaluate(),
        Err(SampleStrideError::EntriesOutsideRange)
    );
}

#[test]
fn sample_stride_inspections_lower_limit() {
    let request = SampleStride {
        entries: 203,
        inspections: 1,
    };
    assert_eq!(request.evaluate(), Ok(203));
}

#[test]
fn sample_stride_inspections_upper_limit() {
    let request = SampleStride {
        entries: 203,
        inspections: 500,
    };
    assert_eq!(request.evaluate(), Ok(1));
}

#[test]
fn sample_stride_inspections_below_minimum() {
    let request = SampleStride {
        entries: 203,
        inspections: 0,
    };
    assert_eq!(
        request.evaluate(),
        Err(SampleStrideError::InspectionsOutsideRange)
    );
}

#[test]
fn sample_stride_inspections_above_maximum() {
    let request = SampleStride {
        entries: 203,
        inspections: 501,
    };
    assert_eq!(
        request.evaluate(),
        Err(SampleStrideError::InspectionsOutsideRange)
    );
}

#[test]
fn hold_deadline_worked_example() {
    let request = HoldDeadline {
        filed_hour: 100,
        review_days: 3,
    };
    assert_eq!(request.evaluate(), Ok(172));
}

#[test]
fn hold_deadline_filed_hour_lower_limit() {
    let request = HoldDeadline {
        filed_hour: 0,
        review_days: 3,
    };
    assert_eq!(request.evaluate(), Ok(72));
}

#[test]
fn hold_deadline_filed_hour_upper_limit() {
    let request = HoldDeadline {
        filed_hour: 8700,
        review_days: 3,
    };
    assert_eq!(request.evaluate(), Ok(8772));
}

#[test]
fn hold_deadline_filed_hour_below_minimum() {
    let request = HoldDeadline {
        filed_hour: -1,
        review_days: 3,
    };
    assert_eq!(
        request.evaluate(),
        Err(HoldDeadlineError::FiledHourOutsideRange)
    );
}

#[test]
fn hold_deadline_filed_hour_above_maximum() {
    let request = HoldDeadline {
        filed_hour: 8701,
        review_days: 3,
    };
    assert_eq!(
        request.evaluate(),
        Err(HoldDeadlineError::FiledHourOutsideRange)
    );
}

#[test]
fn hold_deadline_review_days_lower_limit() {
    let request = HoldDeadline {
        filed_hour: 100,
        review_days: 1,
    };
    assert_eq!(request.evaluate(), Ok(124));
}

#[test]
fn hold_deadline_review_days_upper_limit() {
    let request = HoldDeadline {
        filed_hour: 100,
        review_days: 30,
    };
    assert_eq!(request.evaluate(), Ok(820));
}

#[test]
fn hold_deadline_review_days_below_minimum() {
    let request = HoldDeadline {
        filed_hour: 100,
        review_days: 0,
    };
    assert_eq!(
        request.evaluate(),
        Err(HoldDeadlineError::ReviewDaysOutsideRange)
    );
}

#[test]
fn hold_deadline_review_days_above_maximum() {
    let request = HoldDeadline {
        filed_hour: 100,
        review_days: 31,
    };
    assert_eq!(
        request.evaluate(),
        Err(HoldDeadlineError::ReviewDaysOutsideRange)
    );
}
