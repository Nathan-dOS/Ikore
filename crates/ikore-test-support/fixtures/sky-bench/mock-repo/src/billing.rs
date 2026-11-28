fn ceil_div(numerator: i64, denominator: i64) -> i64 {
    numerator / denominator + i64::from(numerator % denominator != 0)
}

/// The invoice charges whole shipping units using the confirmed billable mass and rounds a partly occupied unit upward.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BillableUnits {
    pub mass_grams: i64,
    pub unit_grams: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BillableUnitsError {
    MassGramsOutsideRange,
    UnitGramsOutsideRange,
}

impl BillableUnits {
    pub fn evaluate(self) -> Result<i64, BillableUnitsError> {
        let Self {
            mass_grams,
            unit_grams,
        } = self;
        if !(0..=70000).contains(&mass_grams) {
            return Err(BillableUnitsError::MassGramsOutsideRange);
        }
        if !(50..=1000).contains(&unit_grams) {
            return Err(BillableUnitsError::UnitGramsOutsideRange);
        }
        Ok(ceil_div(mass_grams, unit_grams))
    }
}

/// Fuel surcharge uses half-up rounding on basis points after applying the levy to the freight subtotal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FuelCharge {
    pub freight_cents: i64,
    pub levy_bp: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FuelChargeError {
    FreightCentsOutsideRange,
    LevyBpOutsideRange,
}

impl FuelCharge {
    pub fn evaluate(self) -> Result<i64, FuelChargeError> {
        let Self {
            freight_cents,
            levy_bp,
        } = self;
        if !(0..=5000000).contains(&freight_cents) {
            return Err(FuelChargeError::FreightCentsOutsideRange);
        }
        if !(0..=2500).contains(&levy_bp) {
            return Err(FuelChargeError::LevyBpOutsideRange);
        }
        Ok((freight_cents * levy_bp + 5000) / 10000)
    }
}

/// A promotional allowance cannot push the merchandise subtotal below zero and does not absorb the separate processing fee.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaxBase {
    pub line_cents: i64,
    pub allowance: i64,
    pub fee_cents: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaxBaseError {
    LineCentsOutsideRange,
    AllowanceOutsideRange,
    FeeCentsOutsideRange,
}

impl TaxBase {
    pub fn evaluate(self) -> Result<i64, TaxBaseError> {
        let Self {
            line_cents,
            allowance,
            fee_cents,
        } = self;
        if !(0..=900000).contains(&line_cents) {
            return Err(TaxBaseError::LineCentsOutsideRange);
        }
        if !(0..=900000).contains(&allowance) {
            return Err(TaxBaseError::AllowanceOutsideRange);
        }
        if !(0..=100000).contains(&fee_cents) {
            return Err(TaxBaseError::FeeCentsOutsideRange);
        }
        Ok(std::cmp::max(0, line_cents - allowance) + fee_cents)
    }
}

/// An invoice becomes due after a contractual number of calendar days counted from ledger posting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvoiceDue {
    pub posted_day: i64,
    pub term_days: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvoiceDueError {
    PostedDayOutsideRange,
    TermDaysOutsideRange,
}

impl InvoiceDue {
    pub fn evaluate(self) -> Result<i64, InvoiceDueError> {
        let Self {
            posted_day,
            term_days,
        } = self;
        if !(0..=3650).contains(&posted_day) {
            return Err(InvoiceDueError::PostedDayOutsideRange);
        }
        if !(0..=90).contains(&term_days) {
            return Err(InvoiceDueError::TermDaysOutsideRange);
        }
        Ok(posted_day + term_days)
    }
}

/// An overpayment cannot turn the arrears total negative because excess receipts are handled in a separate credit ledger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Arrears {
    pub due_cents: i64,
    pub paid_cents: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrearsError {
    DueCentsOutsideRange,
    PaidCentsOutsideRange,
}

impl Arrears {
    pub fn evaluate(self) -> Result<i64, ArrearsError> {
        let Self {
            due_cents,
            paid_cents,
        } = self;
        if !(0..=900000).contains(&due_cents) {
            return Err(ArrearsError::DueCentsOutsideRange);
        }
        if !(0..=900000).contains(&paid_cents) {
            return Err(ArrearsError::PaidCentsOutsideRange);
        }
        Ok(std::cmp::max(0, due_cents - paid_cents))
    }
}

use crate::{customs::Clearance, weighing::MassSlip};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invoice {
    pub reference: String,
    pub base: i64,
    pub surcharge: i64,
    pub duty: i64,
}

impl Invoice {
    pub fn issue(
        slip: &MassSlip,
        clearance: &Clearance,
        unit_price: i64,
        levy: i64,
    ) -> Option<Self> {
        if slip.reference != clearance.reference || !(0..=100000).contains(&unit_price) {
            return None;
        }
        let units = BillableUnits {
            mass_grams: slip.chargeable_grams,
            unit_grams: 500,
        }
        .evaluate()
        .ok()?;
        let base = units.checked_mul(unit_price)?;
        let surcharge = FuelCharge {
            freight_cents: base,
            levy_bp: levy,
        }
        .evaluate()
        .ok()?;
        Some(Self {
            reference: slip.reference.clone(),
            base,
            surcharge,
            duty: clearance.duty_cents,
        })
    }

    pub fn total(&self) -> i64 {
        self.base + self.surcharge + self.duty
    }
}

#[test]
fn invoice_uses_dimensional_mass_and_keeps_duty_out_of_fuel() {
    let slip = MassSlip {
        reference: "P".into(),
        physical_grams: 300,
        chargeable_grams: 1001,
    };
    let mut entry = Clearance {
        reference: "P".into(),
        importer: "Depot".into(),
        duty_cents: 450,
    };
    assert_eq!(
        Invoice::issue(&slip, &entry, 100, 1000).unwrap().total(),
        780
    );
    entry.reference = "Q".into();
    assert!(Invoice::issue(&slip, &entry, 100, 1000).is_none());
}
