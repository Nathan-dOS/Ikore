use parcel_clearinghouse::billing::*;
#[test]
fn billable_units_worked_example() {
    let request = BillableUnits {
        mass_grams: 1025,
        unit_grams: 500,
    };
    assert_eq!(request.evaluate(), Ok(3));
}

#[test]
fn billable_units_mass_grams_lower_limit() {
    let request = BillableUnits {
        mass_grams: 0,
        unit_grams: 500,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn billable_units_mass_grams_upper_limit() {
    let request = BillableUnits {
        mass_grams: 70000,
        unit_grams: 500,
    };
    assert_eq!(request.evaluate(), Ok(140));
}

#[test]
fn billable_units_mass_grams_below_minimum() {
    let request = BillableUnits {
        mass_grams: -1,
        unit_grams: 500,
    };
    assert_eq!(
        request.evaluate(),
        Err(BillableUnitsError::MassGramsOutsideRange)
    );
}

#[test]
fn billable_units_mass_grams_above_maximum() {
    let request = BillableUnits {
        mass_grams: 70001,
        unit_grams: 500,
    };
    assert_eq!(
        request.evaluate(),
        Err(BillableUnitsError::MassGramsOutsideRange)
    );
}

#[test]
fn billable_units_unit_grams_lower_limit() {
    let request = BillableUnits {
        mass_grams: 1025,
        unit_grams: 50,
    };
    assert_eq!(request.evaluate(), Ok(21));
}

#[test]
fn billable_units_unit_grams_upper_limit() {
    let request = BillableUnits {
        mass_grams: 1025,
        unit_grams: 1000,
    };
    assert_eq!(request.evaluate(), Ok(2));
}

#[test]
fn billable_units_unit_grams_below_minimum() {
    let request = BillableUnits {
        mass_grams: 1025,
        unit_grams: 49,
    };
    assert_eq!(
        request.evaluate(),
        Err(BillableUnitsError::UnitGramsOutsideRange)
    );
}

#[test]
fn billable_units_unit_grams_above_maximum() {
    let request = BillableUnits {
        mass_grams: 1025,
        unit_grams: 1001,
    };
    assert_eq!(
        request.evaluate(),
        Err(BillableUnitsError::UnitGramsOutsideRange)
    );
}

#[test]
fn fuel_charge_worked_example() {
    let request = FuelCharge {
        freight_cents: 10000,
        levy_bp: 125,
    };
    assert_eq!(request.evaluate(), Ok(125));
}

#[test]
fn fuel_charge_freight_cents_lower_limit() {
    let request = FuelCharge {
        freight_cents: 0,
        levy_bp: 125,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn fuel_charge_freight_cents_upper_limit() {
    let request = FuelCharge {
        freight_cents: 5000000,
        levy_bp: 125,
    };
    assert_eq!(request.evaluate(), Ok(62500));
}

#[test]
fn fuel_charge_freight_cents_below_minimum() {
    let request = FuelCharge {
        freight_cents: -1,
        levy_bp: 125,
    };
    assert_eq!(
        request.evaluate(),
        Err(FuelChargeError::FreightCentsOutsideRange)
    );
}

#[test]
fn fuel_charge_freight_cents_above_maximum() {
    let request = FuelCharge {
        freight_cents: 5000001,
        levy_bp: 125,
    };
    assert_eq!(
        request.evaluate(),
        Err(FuelChargeError::FreightCentsOutsideRange)
    );
}

#[test]
fn fuel_charge_levy_bp_lower_limit() {
    let request = FuelCharge {
        freight_cents: 10000,
        levy_bp: 0,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn fuel_charge_levy_bp_upper_limit() {
    let request = FuelCharge {
        freight_cents: 10000,
        levy_bp: 2500,
    };
    assert_eq!(request.evaluate(), Ok(2500));
}

#[test]
fn fuel_charge_levy_bp_below_minimum() {
    let request = FuelCharge {
        freight_cents: 10000,
        levy_bp: -1,
    };
    assert_eq!(request.evaluate(), Err(FuelChargeError::LevyBpOutsideRange));
}

#[test]
fn fuel_charge_levy_bp_above_maximum() {
    let request = FuelCharge {
        freight_cents: 10000,
        levy_bp: 2501,
    };
    assert_eq!(request.evaluate(), Err(FuelChargeError::LevyBpOutsideRange));
}

#[test]
fn tax_base_worked_example() {
    let request = TaxBase {
        line_cents: 9000,
        allowance: 2500,
        fee_cents: 80,
    };
    assert_eq!(request.evaluate(), Ok(6580));
}

#[test]
fn tax_base_line_cents_lower_limit() {
    let request = TaxBase {
        line_cents: 0,
        allowance: 2500,
        fee_cents: 80,
    };
    assert_eq!(request.evaluate(), Ok(80));
}

#[test]
fn tax_base_line_cents_upper_limit() {
    let request = TaxBase {
        line_cents: 900000,
        allowance: 2500,
        fee_cents: 80,
    };
    assert_eq!(request.evaluate(), Ok(897580));
}

#[test]
fn tax_base_line_cents_below_minimum() {
    let request = TaxBase {
        line_cents: -1,
        allowance: 2500,
        fee_cents: 80,
    };
    assert_eq!(request.evaluate(), Err(TaxBaseError::LineCentsOutsideRange));
}

#[test]
fn tax_base_line_cents_above_maximum() {
    let request = TaxBase {
        line_cents: 900001,
        allowance: 2500,
        fee_cents: 80,
    };
    assert_eq!(request.evaluate(), Err(TaxBaseError::LineCentsOutsideRange));
}

#[test]
fn tax_base_allowance_lower_limit() {
    let request = TaxBase {
        line_cents: 9000,
        allowance: 0,
        fee_cents: 80,
    };
    assert_eq!(request.evaluate(), Ok(9080));
}

#[test]
fn tax_base_allowance_upper_limit() {
    let request = TaxBase {
        line_cents: 9000,
        allowance: 900000,
        fee_cents: 80,
    };
    assert_eq!(request.evaluate(), Ok(80));
}

#[test]
fn tax_base_allowance_below_minimum() {
    let request = TaxBase {
        line_cents: 9000,
        allowance: -1,
        fee_cents: 80,
    };
    assert_eq!(request.evaluate(), Err(TaxBaseError::AllowanceOutsideRange));
}

#[test]
fn tax_base_allowance_above_maximum() {
    let request = TaxBase {
        line_cents: 9000,
        allowance: 900001,
        fee_cents: 80,
    };
    assert_eq!(request.evaluate(), Err(TaxBaseError::AllowanceOutsideRange));
}

#[test]
fn tax_base_fee_cents_lower_limit() {
    let request = TaxBase {
        line_cents: 9000,
        allowance: 2500,
        fee_cents: 0,
    };
    assert_eq!(request.evaluate(), Ok(6500));
}

#[test]
fn tax_base_fee_cents_upper_limit() {
    let request = TaxBase {
        line_cents: 9000,
        allowance: 2500,
        fee_cents: 100000,
    };
    assert_eq!(request.evaluate(), Ok(106500));
}

#[test]
fn tax_base_fee_cents_below_minimum() {
    let request = TaxBase {
        line_cents: 9000,
        allowance: 2500,
        fee_cents: -1,
    };
    assert_eq!(request.evaluate(), Err(TaxBaseError::FeeCentsOutsideRange));
}

#[test]
fn tax_base_fee_cents_above_maximum() {
    let request = TaxBase {
        line_cents: 9000,
        allowance: 2500,
        fee_cents: 100001,
    };
    assert_eq!(request.evaluate(), Err(TaxBaseError::FeeCentsOutsideRange));
}

#[test]
fn invoice_due_worked_example() {
    let request = InvoiceDue {
        posted_day: 20,
        term_days: 45,
    };
    assert_eq!(request.evaluate(), Ok(65));
}

#[test]
fn invoice_due_posted_day_lower_limit() {
    let request = InvoiceDue {
        posted_day: 0,
        term_days: 45,
    };
    assert_eq!(request.evaluate(), Ok(45));
}

#[test]
fn invoice_due_posted_day_upper_limit() {
    let request = InvoiceDue {
        posted_day: 3650,
        term_days: 45,
    };
    assert_eq!(request.evaluate(), Ok(3695));
}

#[test]
fn invoice_due_posted_day_below_minimum() {
    let request = InvoiceDue {
        posted_day: -1,
        term_days: 45,
    };
    assert_eq!(
        request.evaluate(),
        Err(InvoiceDueError::PostedDayOutsideRange)
    );
}

#[test]
fn invoice_due_posted_day_above_maximum() {
    let request = InvoiceDue {
        posted_day: 3651,
        term_days: 45,
    };
    assert_eq!(
        request.evaluate(),
        Err(InvoiceDueError::PostedDayOutsideRange)
    );
}

#[test]
fn invoice_due_term_days_lower_limit() {
    let request = InvoiceDue {
        posted_day: 20,
        term_days: 0,
    };
    assert_eq!(request.evaluate(), Ok(20));
}

#[test]
fn invoice_due_term_days_upper_limit() {
    let request = InvoiceDue {
        posted_day: 20,
        term_days: 90,
    };
    assert_eq!(request.evaluate(), Ok(110));
}

#[test]
fn invoice_due_term_days_below_minimum() {
    let request = InvoiceDue {
        posted_day: 20,
        term_days: -1,
    };
    assert_eq!(
        request.evaluate(),
        Err(InvoiceDueError::TermDaysOutsideRange)
    );
}

#[test]
fn invoice_due_term_days_above_maximum() {
    let request = InvoiceDue {
        posted_day: 20,
        term_days: 91,
    };
    assert_eq!(
        request.evaluate(),
        Err(InvoiceDueError::TermDaysOutsideRange)
    );
}

#[test]
fn arrears_worked_example() {
    let request = Arrears {
        due_cents: 6900,
        paid_cents: 2500,
    };
    assert_eq!(request.evaluate(), Ok(4400));
}

#[test]
fn arrears_due_cents_lower_limit() {
    let request = Arrears {
        due_cents: 0,
        paid_cents: 2500,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn arrears_due_cents_upper_limit() {
    let request = Arrears {
        due_cents: 900000,
        paid_cents: 2500,
    };
    assert_eq!(request.evaluate(), Ok(897500));
}

#[test]
fn arrears_due_cents_below_minimum() {
    let request = Arrears {
        due_cents: -1,
        paid_cents: 2500,
    };
    assert_eq!(request.evaluate(), Err(ArrearsError::DueCentsOutsideRange));
}

#[test]
fn arrears_due_cents_above_maximum() {
    let request = Arrears {
        due_cents: 900001,
        paid_cents: 2500,
    };
    assert_eq!(request.evaluate(), Err(ArrearsError::DueCentsOutsideRange));
}

#[test]
fn arrears_paid_cents_lower_limit() {
    let request = Arrears {
        due_cents: 6900,
        paid_cents: 0,
    };
    assert_eq!(request.evaluate(), Ok(6900));
}

#[test]
fn arrears_paid_cents_upper_limit() {
    let request = Arrears {
        due_cents: 6900,
        paid_cents: 900000,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn arrears_paid_cents_below_minimum() {
    let request = Arrears {
        due_cents: 6900,
        paid_cents: -1,
    };
    assert_eq!(request.evaluate(), Err(ArrearsError::PaidCentsOutsideRange));
}

#[test]
fn arrears_paid_cents_above_maximum() {
    let request = Arrears {
        due_cents: 6900,
        paid_cents: 900001,
    };
    assert_eq!(request.evaluate(), Err(ArrearsError::PaidCentsOutsideRange));
}
