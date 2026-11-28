fn ceil_div(numerator: i64, denominator: i64) -> i64 {
    numerator / denominator + i64::from(numerator % denominator != 0)
}

/// The settlement office rounds the reserved holdback upward before releasing the remaining cleared balance to the carrier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PayoutAmount {
    pub cleared_cents: i64,
    pub holdback_bp: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PayoutAmountError {
    ClearedCentsOutsideRange,
    HoldbackBpOutsideRange,
}

impl PayoutAmount {
    pub fn evaluate(self) -> Result<i64, PayoutAmountError> {
        let Self {
            cleared_cents,
            holdback_bp,
        } = self;
        if !(0..=900000).contains(&cleared_cents) {
            return Err(PayoutAmountError::ClearedCentsOutsideRange);
        }
        if !(0..=3000).contains(&holdback_bp) {
            return Err(PayoutAmountError::HoldbackBpOutsideRange);
        }
        Ok(cleared_cents - ceil_div(cleared_cents * holdback_bp, 10000))
    }
}

/// The bank schedule projects UTC into local minutes of day and wraps the resulting time at midnight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BankCutoff {
    pub utc_minute: i64,
    pub offset_minutes: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BankCutoffError {
    UtcMinuteOutsideRange,
    OffsetMinutesOutsideRange,
}

impl BankCutoff {
    pub fn evaluate(self) -> Result<i64, BankCutoffError> {
        let Self {
            utc_minute,
            offset_minutes,
        } = self;
        if !(0..=1439).contains(&utc_minute) {
            return Err(BankCutoffError::UtcMinuteOutsideRange);
        }
        if !(0..=840).contains(&offset_minutes) {
            return Err(BankCutoffError::OffsetMinutesOutsideRange);
        }
        Ok((utc_minute + offset_minutes) % 1440)
    }
}

/// A bank file cannot exceed its transfer limit and the last incomplete bundle still gets its own control record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WireBundles {
    pub transfers: i64,
    pub per_file: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireBundlesError {
    TransfersOutsideRange,
    PerFileOutsideRange,
}

impl WireBundles {
    pub fn evaluate(self) -> Result<i64, WireBundlesError> {
        let Self {
            transfers,
            per_file,
        } = self;
        if !(0..=5000).contains(&transfers) {
            return Err(WireBundlesError::TransfersOutsideRange);
        }
        if !(1..=250).contains(&per_file) {
            return Err(WireBundlesError::PerFileOutsideRange);
        }
        Ok(ceil_div(transfers, per_file))
    }
}

/// A signed difference reports whether the clearing account must retain more reserve or release an existing excess.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReserveDelta {
    pub target_reserve: i64,
    pub held_cents: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReserveDeltaError {
    TargetReserveOutsideRange,
    HeldCentsOutsideRange,
}

impl ReserveDelta {
    pub fn evaluate(self) -> Result<i64, ReserveDeltaError> {
        let Self {
            target_reserve,
            held_cents,
        } = self;
        if !(0..=900000).contains(&target_reserve) {
            return Err(ReserveDeltaError::TargetReserveOutsideRange);
        }
        if !(0..=900000).contains(&held_cents) {
            return Err(ReserveDeltaError::HeldCentsOutsideRange);
        }
        Ok(target_reserve - held_cents)
    }
}

/// The bank statement is reconciled on signed net proceeds after subtracting reversals and the settlement fee.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReconcileNet {
    pub credits: i64,
    pub reversals: i64,
    pub bank_fee: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReconcileNetError {
    CreditsOutsideRange,
    ReversalsOutsideRange,
    BankFeeOutsideRange,
}

impl ReconcileNet {
    pub fn evaluate(self) -> Result<i64, ReconcileNetError> {
        let Self {
            credits,
            reversals,
            bank_fee,
        } = self;
        if !(0..=5000000).contains(&credits) {
            return Err(ReconcileNetError::CreditsOutsideRange);
        }
        if !(0..=1000000).contains(&reversals) {
            return Err(ReconcileNetError::ReversalsOutsideRange);
        }
        if !(0..=100000).contains(&bank_fee) {
            return Err(ReconcileNetError::BankFeeOutsideRange);
        }
        Ok(credits - reversals - bank_fee)
    }
}

use crate::billing::Invoice;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub struct SettlementBatch {
    payees: BTreeMap<String, i64>,
    references: BTreeSet<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct BankOrder {
    pub beneficiary: String,
    pub released: i64,
    pub retained: i64,
}

impl SettlementBatch {
    pub fn accept(&mut self, account: &str, invoice: &Invoice) -> bool {
        if account.trim().is_empty() || self.references.contains(&invoice.reference) {
            return false;
        }
        let previous = self.payees.get(account).copied().unwrap_or(0);
        let Some(updated) = previous.checked_add(invoice.total()) else {
            return false;
        };
        if !(0..=900000).contains(&updated) {
            return false;
        }
        self.payees.insert(account.into(), updated);
        self.references.insert(invoice.reference.clone());
        true
    }

    pub fn orders(&self, reserve: i64) -> Option<Vec<BankOrder>> {
        self.payees
            .iter()
            .map(|(beneficiary, cleared)| {
                let released = PayoutAmount {
                    cleared_cents: *cleared,
                    holdback_bp: reserve,
                }
                .evaluate()
                .ok()?;
                Some(BankOrder {
                    beneficiary: beneficiary.clone(),
                    released,
                    retained: cleared - released,
                })
            })
            .collect()
    }
}

#[test]
fn settlement_rejects_cross_account_replay_of_an_invoice() {
    let mut batch = SettlementBatch::default();
    let fee = Invoice {
        reference: "P".into(),
        base: 900,
        surcharge: 10,
        duty: 90,
    };
    assert!(batch.accept("A", &fee));
    assert!(!batch.accept("B", &fee));
    assert_eq!(
        batch.orders(100).unwrap(),
        vec![BankOrder {
            beneficiary: "A".into(),
            released: 990,
            retained: 10
        }]
    );
}
