fn ceil_div(numerator: i64, denominator: i64) -> i64 {
    numerator / denominator + i64::from(numerator % denominator != 0)
}

/// The collection desk keeps a proposed arrival on its local clock until the opening minute plus the hold period.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReservationExpiry {
    pub opened_minute: i64,
    pub hold_minutes: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReservationExpiryError {
    OpenedMinuteOutsideRange,
    HoldMinutesOutsideRange,
}

impl ReservationExpiry {
    pub fn evaluate(self) -> Result<i64, ReservationExpiryError> {
        let Self {
            opened_minute,
            hold_minutes,
        } = self;
        if !(0..=525600).contains(&opened_minute) {
            return Err(ReservationExpiryError::OpenedMinuteOutsideRange);
        }
        if !(1..=90).contains(&hold_minutes) {
            return Err(ReservationExpiryError::HoldMinutesOutsideRange);
        }
        Ok(opened_minute + hold_minutes)
    }
}

/// Paper allocation rounds the requested labels and the reserve up to whole rolls before the morning appointments begin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LabelRolls {
    pub shipments: i64,
    pub labels_per_roll: i64,
    pub spare_labels: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LabelRollsError {
    ShipmentsOutsideRange,
    LabelsPerRollOutsideRange,
    SpareLabelsOutsideRange,
}

impl LabelRolls {
    pub fn evaluate(self) -> Result<i64, LabelRollsError> {
        let Self {
            shipments,
            labels_per_roll,
            spare_labels,
        } = self;
        if !(1..=1200).contains(&shipments) {
            return Err(LabelRollsError::ShipmentsOutsideRange);
        }
        if !(40..=160).contains(&labels_per_roll) {
            return Err(LabelRollsError::LabelsPerRollOutsideRange);
        }
        if !(0..=100).contains(&spare_labels) {
            return Err(LabelRollsError::SpareLabelsOutsideRange);
        }
        Ok(ceil_div(shipments + spare_labels, labels_per_roll))
    }
}

/// Appointment envelopes consume two counter slots while a walk-in consumes one, and a clerk covers twenty-four slots in a shift.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CounterStaff {
    pub walk_ins: i64,
    pub appointments: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CounterStaffError {
    WalkInsOutsideRange,
    AppointmentsOutsideRange,
}

impl CounterStaff {
    pub fn evaluate(self) -> Result<i64, CounterStaffError> {
        let Self {
            walk_ins,
            appointments,
        } = self;
        if !(0..=480).contains(&walk_ins) {
            return Err(CounterStaffError::WalkInsOutsideRange);
        }
        if !(0..=240).contains(&appointments) {
            return Err(CounterStaffError::AppointmentsOutsideRange);
        }
        Ok(ceil_div(walk_ins + 2 * appointments, 24))
    }
}

/// A promised collection and a protected emergency place both reduce the number of counters that the receptionist can offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenPlaces {
    pub bay_quota: i64,
    pub booked: i64,
    pub reserved: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenPlacesError {
    BayQuotaOutsideRange,
    BookedOutsideRange,
    ReservedOutsideRange,
}

impl OpenPlaces {
    pub fn evaluate(self) -> Result<i64, OpenPlacesError> {
        let Self {
            bay_quota,
            booked,
            reserved,
        } = self;
        if !(1..=120).contains(&bay_quota) {
            return Err(OpenPlacesError::BayQuotaOutsideRange);
        }
        if !(0..=120).contains(&booked) {
            return Err(OpenPlacesError::BookedOutsideRange);
        }
        if !(0..=24).contains(&reserved) {
            return Err(OpenPlacesError::ReservedOutsideRange);
        }
        Ok(std::cmp::max(0, bay_quota - booked - reserved))
    }
}

/// Receipt identifiers reserve four trailing digits for the daily counter so a new business day can begin again at one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReceiptSequence {
    pub business_day: i64,
    pub ticket_index: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReceiptSequenceError {
    BusinessDayOutsideRange,
    TicketIndexOutsideRange,
}

impl ReceiptSequence {
    pub fn evaluate(self) -> Result<i64, ReceiptSequenceError> {
        let Self {
            business_day,
            ticket_index,
        } = self;
        if !(1..=366).contains(&business_day) {
            return Err(ReceiptSequenceError::BusinessDayOutsideRange);
        }
        if !(1..=9999).contains(&ticket_index) {
            return Err(ReceiptSequenceError::TicketIndexOutsideRange);
        }
        Ok(business_day * 10000 + ticket_index)
    }
}

use std::collections::{BTreeMap, VecDeque};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Booking {
    pub reference: String,
    pub customer: String,
    pub expires_at: i64,
    pub sequence: i64,
}

#[derive(Default)]
pub struct CollectionDesk {
    reservations: BTreeMap<String, Booking>,
    waiting: VecDeque<String>,
    issued: i64,
}

impl CollectionDesk {
    pub fn reserve(
        &mut self,
        reference: &str,
        customer: &str,
        now: i64,
        hold: i64,
    ) -> Option<Booking> {
        if reference.trim().is_empty()
            || customer.trim().is_empty()
            || self.reservations.contains_key(reference)
        {
            return None;
        }
        let expires_at = ReservationExpiry {
            opened_minute: now,
            hold_minutes: hold,
        }
        .evaluate()
        .ok()?;
        let next = self.issued.checked_add(1)?;
        let booking = Booking {
            reference: reference.into(),
            customer: customer.into(),
            expires_at,
            sequence: next,
        };
        self.waiting.push_back(reference.into());
        self.reservations.insert(reference.into(), booking.clone());
        self.issued = next;
        Some(booking)
    }

    pub fn admit_next(&mut self, minute: i64) -> Option<Booking> {
        while let Some(reference) = self.waiting.pop_front() {
            if let Some(reservation) = self.reservations.remove(&reference) {
                if minute < reservation.expires_at {
                    return Some(reservation);
                }
            }
        }
        None
    }

    pub fn cancel(&mut self, reference: &str) -> bool {
        self.waiting.retain(|r| r != reference);
        self.reservations.remove(reference).is_some()
    }
}

#[test]
fn cancelled_reservation_can_be_reissued_at_the_back() {
    let mut desk = CollectionDesk::default();
    desk.reserve("A", "Museum", 100, 10).unwrap();
    desk.reserve("B", "Library", 101, 20).unwrap();
    assert!(desk.cancel("A"));
    let replacement = desk.reserve("A", "Museum", 102, 10).unwrap();
    assert_eq!(replacement.sequence, 3);
    assert_eq!(desk.admit_next(110).unwrap().reference, "B");
    assert!(desk.admit_next(112).is_none());
}
