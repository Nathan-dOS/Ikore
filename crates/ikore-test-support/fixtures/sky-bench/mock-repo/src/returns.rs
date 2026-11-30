fn ceil_div(numerator: i64, denominator: i64) -> i64 {
    numerator / denominator + i64::from(numerator % denominator != 0)
}

/// The reverse desk anchors the last acceptable return day to the original sale date rather than the day the customer submitted a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RefundWindow {
    pub sale_day: i64,
    pub grace_days: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefundWindowError {
    SaleDayOutsideRange,
    GraceDaysOutsideRange,
}

impl RefundWindow {
    pub fn evaluate(self) -> Result<i64, RefundWindowError> {
        let Self {
            sale_day,
            grace_days,
        } = self;
        if !(0..=3650).contains(&sale_day) {
            return Err(RefundWindowError::SaleDayOutsideRange);
        }
        if !(1..=60).contains(&grace_days) {
            return Err(RefundWindowError::GraceDaysOutsideRange);
        }
        Ok(sale_day + grace_days)
    }
}

/// The restocking deduction takes a whole-cent percentage rounded down in the customer's favour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestockFee {
    pub paid_cents: i64,
    pub fee_percent: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestockFeeError {
    PaidCentsOutsideRange,
    FeePercentOutsideRange,
}

impl RestockFee {
    pub fn evaluate(self) -> Result<i64, RestockFeeError> {
        let Self {
            paid_cents,
            fee_percent,
        } = self;
        if !(0..=500000).contains(&paid_cents) {
            return Err(RestockFeeError::PaidCentsOutsideRange);
        }
        if !(0..=35).contains(&fee_percent) {
            return Err(RestockFeeError::FeePercentOutsideRange);
        }
        Ok(paid_cents * fee_percent / 100)
    }
}

/// Recovered units become available only after damaged articles and units reserved for inspection are subtracted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsableStock {
    pub received_units: i64,
    pub damaged_units: i64,
    pub reserved_units: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsableStockError {
    ReceivedUnitsOutsideRange,
    DamagedUnitsOutsideRange,
    ReservedUnitsOutsideRange,
}

impl UsableStock {
    pub fn evaluate(self) -> Result<i64, UsableStockError> {
        let Self {
            received_units,
            damaged_units,
            reserved_units,
        } = self;
        if !(0..=2000).contains(&received_units) {
            return Err(UsableStockError::ReceivedUnitsOutsideRange);
        }
        if !(0..=2000).contains(&damaged_units) {
            return Err(UsableStockError::DamagedUnitsOutsideRange);
        }
        if !(0..=500).contains(&reserved_units) {
            return Err(UsableStockError::ReservedUnitsOutsideRange);
        }
        Ok(std::cmp::max(
            0,
            received_units - damaged_units - reserved_units,
        ))
    }
}

/// A collection van needs another circuit for a partly filled final group of reverse parcels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PickupCycles {
    pub reverse_bags: i64,
    pub capacity_bags: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickupCyclesError {
    ReverseBagsOutsideRange,
    CapacityBagsOutsideRange,
}

impl PickupCycles {
    pub fn evaluate(self) -> Result<i64, PickupCyclesError> {
        let Self {
            reverse_bags,
            capacity_bags,
        } = self;
        if !(0..=250).contains(&reverse_bags) {
            return Err(PickupCyclesError::ReverseBagsOutsideRange);
        }
        if !(1..=25).contains(&capacity_bags) {
            return Err(PickupCyclesError::CapacityBagsOutsideRange);
        }
        Ok(ceil_div(reverse_bags, capacity_bags))
    }
}

/// The reverse ledger subtracts previous credits and the agreed handling deduction before issuing any further customer credit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CreditCeiling {
    pub paid_amount: i64,
    pub prior_credit: i64,
    pub deduction: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CreditCeilingError {
    PaidAmountOutsideRange,
    PriorCreditOutsideRange,
    DeductionOutsideRange,
}

impl CreditCeiling {
    pub fn evaluate(self) -> Result<i64, CreditCeilingError> {
        let Self {
            paid_amount,
            prior_credit,
            deduction,
        } = self;
        if !(0..=750000).contains(&paid_amount) {
            return Err(CreditCeilingError::PaidAmountOutsideRange);
        }
        if !(0..=750000).contains(&prior_credit) {
            return Err(CreditCeilingError::PriorCreditOutsideRange);
        }
        if !(0..=100000).contains(&deduction) {
            return Err(CreditCeilingError::DeductionOutsideRange);
        }
        Ok(std::cmp::max(0, paid_amount - prior_credit - deduction))
    }
}

use crate::tracking::JourneyLog;

pub enum Inspection {
    Sealed,
    Opened { missing_pieces: u16 },
    Damaged,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Disposition {
    Reshelve(i64),
    Repair(i64),
    Quarantine,
}

pub fn inspect(
    log: &JourneyLog,
    reference: &str,
    request_day: i64,
    paid: i64,
    condition: Inspection,
) -> Option<Disposition> {
    let received = log.first_signature(reference)? / 1440;
    let expires = RefundWindow {
        sale_day: received,
        grace_days: 30,
    }
    .evaluate()
    .ok()?;
    if request_day < received || request_day > expires || !(0..=500000).contains(&paid) {
        return None;
    }
    match condition {
        Inspection::Sealed => Some(Disposition::Reshelve(paid)),
        Inspection::Opened { missing_pieces: 0 } => {
            let fee = RestockFee {
                paid_cents: paid,
                fee_percent: 12,
            }
            .evaluate()
            .ok()?;
            Some(Disposition::Repair(paid - fee))
        }
        Inspection::Opened { .. } | Inspection::Damaged => Some(Disposition::Quarantine),
    }
}

#[test]
fn reverse_desk_requires_a_recorded_signature() {
    let mut log = JourneyLog::default();
    assert_eq!(inspect(&log, "R", 4, 500, Inspection::Sealed), None);
    log.record(&crate::delivery::Handover::Signed {
        reference: "R".into(),
        minute: 1440,
        recipient: "Kit".into(),
    });
    assert_eq!(
        inspect(&log, "R", 31, 500, Inspection::Opened { missing_pieces: 0 }),
        Some(Disposition::Repair(440))
    );
    assert_eq!(inspect(&log, "R", 32, 500, Inspection::Sealed), None);
}
