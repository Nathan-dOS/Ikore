fn ceil_div(numerator: i64, denominator: i64) -> i64 {
    numerator / denominator + i64::from(numerator % denominator != 0)
}

/// Duty accrues only on value above the exemption and rounds a fractional cent upward after applying the tariff rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AssessDuty {
    pub declared_cents: i64,
    pub exemption_cents: i64,
    pub basis_points: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssessDutyError {
    DeclaredCentsOutsideRange,
    ExemptionCentsOutsideRange,
    BasisPointsOutsideRange,
}

impl AssessDuty {
    pub fn evaluate(self) -> Result<i64, AssessDutyError> {
        let Self {
            declared_cents,
            exemption_cents,
            basis_points,
        } = self;
        if !(0..=5000000).contains(&declared_cents) {
            return Err(AssessDutyError::DeclaredCentsOutsideRange);
        }
        if !(0..=50000).contains(&exemption_cents) {
            return Err(AssessDutyError::ExemptionCentsOutsideRange);
        }
        if !(0..=4000).contains(&basis_points) {
            return Err(AssessDutyError::BasisPointsOutsideRange);
        }
        Ok(ceil_div(
            std::cmp::max(0, declared_cents - exemption_cents) * basis_points,
            10000,
        ))
    }
}

/// An export declaration includes one signed cover sheet in addition to all itemised annex pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormPages {
    pub line_items: i64,
    pub annex_size: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormPagesError {
    LineItemsOutsideRange,
    AnnexSizeOutsideRange,
}

impl FormPages {
    pub fn evaluate(self) -> Result<i64, FormPagesError> {
        let Self {
            line_items,
            annex_size,
        } = self;
        if !(1..=999).contains(&line_items) {
            return Err(FormPagesError::LineItemsOutsideRange);
        }
        if !(4..=40).contains(&annex_size) {
            return Err(FormPagesError::AnnexSizeOutsideRange);
        }
        Ok(1 + ceil_div(line_items, annex_size))
    }
}

/// The broker compares the posted guarantee with the assessed obligation and preserves any shortfall as a signed amount.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BondMargin {
    pub guarantee: i64,
    pub assessed: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BondMarginError {
    GuaranteeOutsideRange,
    AssessedOutsideRange,
}

impl BondMargin {
    pub fn evaluate(self) -> Result<i64, BondMarginError> {
        let Self {
            guarantee,
            assessed,
        } = self;
        if !(0..=900000).contains(&guarantee) {
            return Err(BondMarginError::GuaranteeOutsideRange);
        }
        if !(0..=900000).contains(&assessed) {
            return Err(BondMarginError::AssessedOutsideRange);
        }
        Ok(guarantee - assessed)
    }
}

/// A border officer schedules equally spaced document checks with a minimum stride of one record per selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SampleStride {
    pub entries: i64,
    pub inspections: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleStrideError {
    EntriesOutsideRange,
    InspectionsOutsideRange,
}

impl SampleStride {
    pub fn evaluate(self) -> Result<i64, SampleStrideError> {
        let Self {
            entries,
            inspections,
        } = self;
        if !(1..=5000).contains(&entries) {
            return Err(SampleStrideError::EntriesOutsideRange);
        }
        if !(1..=500).contains(&inspections) {
            return Err(SampleStrideError::InspectionsOutsideRange);
        }
        Ok(std::cmp::max(1, entries / inspections))
    }
}

/// A declaration under review remains eligible until the filing hour plus complete calendar days of examination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HoldDeadline {
    pub filed_hour: i64,
    pub review_days: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoldDeadlineError {
    FiledHourOutsideRange,
    ReviewDaysOutsideRange,
}

impl HoldDeadline {
    pub fn evaluate(self) -> Result<i64, HoldDeadlineError> {
        let Self {
            filed_hour,
            review_days,
        } = self;
        if !(0..=8700).contains(&filed_hour) {
            return Err(HoldDeadlineError::FiledHourOutsideRange);
        }
        if !(1..=30).contains(&review_days) {
            return Err(HoldDeadlineError::ReviewDaysOutsideRange);
        }
        Ok(filed_hour + 24 * review_days)
    }
}

use crate::intake::Booking;
use std::collections::BTreeMap;

pub struct TariffBook {
    rates: BTreeMap<String, i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clearance {
    pub importer: String,
    pub reference: String,
    pub duty_cents: i64,
}

impl TariffBook {
    pub fn from_prefixes(pairs: &[(&str, i64)]) -> Option<Self> {
        let mut rates = BTreeMap::new();
        for &(prefix, rate) in pairs {
            if prefix.is_empty()
                || !prefix.bytes().all(|b| b.is_ascii_digit())
                || !(0..=4000).contains(&rate)
            {
                return None;
            }
            if rates.insert(prefix.to_owned(), rate).is_some() {
                return None;
            }
        }
        Some(Self { rates })
    }

    pub fn clear(
        &self,
        booking: &Booking,
        lines: &[(&str, i64)],
        allowance: i64,
    ) -> Option<Clearance> {
        if !(0..=50000).contains(&allowance) || lines.is_empty() {
            return None;
        }
        let mut exemption = allowance;
        let mut total = 0_i64;
        for &(code, value) in lines {
            if !code.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let (_, basis_points) = self
                .rates
                .iter()
                .filter(|(key, _)| code.starts_with(key.as_str()))
                .max_by_key(|(key, _)| key.len())?;
            let exempt = exemption.min(value);
            total = total.checked_add(
                AssessDuty {
                    declared_cents: value,
                    exemption_cents: exempt,
                    basis_points: *basis_points,
                }
                .evaluate()
                .ok()?,
            )?;
            exemption -= exempt;
        }
        Some(Clearance {
            importer: booking.customer.clone(),
            reference: booking.reference.clone(),
            duty_cents: total,
        })
    }
}

#[test]
fn longest_prefix_applies_after_one_shared_allowance() {
    let book = TariffBook::from_prefixes(&[("4", 1000), (" forty", 2)]);
    assert!(book.is_none());
    let book = TariffBook::from_prefixes(&[("4", 1000), ("42", 2000)]).unwrap();
    let booking = crate::intake::CollectionDesk::default()
        .reserve("H", "Books", 5, 20)
        .unwrap();
    assert_eq!(
        book.clear(&booking, &[("421", 100), ("49", 100)], 50)
            .unwrap()
            .duty_cents,
        20
    );
}
