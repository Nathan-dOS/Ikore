/// A doorstep promise combines the starting slot, the final driving leg and the permitted grace period.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArrivalWindow {
    pub slot_start: i64,
    pub grace_minutes: i64,
    pub travel_minutes: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrivalWindowError {
    SlotStartOutsideRange,
    GraceMinutesOutsideRange,
    TravelMinutesOutsideRange,
}

impl ArrivalWindow {
    pub fn evaluate(self) -> Result<i64, ArrivalWindowError> {
        let Self {
            slot_start,
            grace_minutes,
            travel_minutes,
        } = self;
        if !(0..=1439).contains(&slot_start) {
            return Err(ArrivalWindowError::SlotStartOutsideRange);
        }
        if !(0..=45).contains(&grace_minutes) {
            return Err(ArrivalWindowError::GraceMinutesOutsideRange);
        }
        if !(0..=300).contains(&travel_minutes) {
            return Err(ArrivalWindowError::TravelMinutesOutsideRange);
        }
        Ok(slot_start + travel_minutes + grace_minutes)
    }
}

/// A locker keypad uses the four-digit residue of the route, stop and local salt, retaining leading zeroes on display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LockerPin {
    pub route_id: i64,
    pub stop_id: i64,
    pub salt: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockerPinError {
    RouteIdOutsideRange,
    StopIdOutsideRange,
    SaltOutsideRange,
}

impl LockerPin {
    pub fn evaluate(self) -> Result<i64, LockerPinError> {
        let Self {
            route_id,
            stop_id,
            salt,
        } = self;
        if !(1..=9999).contains(&route_id) {
            return Err(LockerPinError::RouteIdOutsideRange);
        }
        if !(1..=500).contains(&stop_id) {
            return Err(LockerPinError::StopIdOutsideRange);
        }
        if !(0..=9999).contains(&salt) {
            return Err(LockerPinError::SaltOutsideRange);
        }
        Ok((route_id * 37 + stop_id * 23 + salt) % 10000)
    }
}

/// Each missed doorstep attempt doubles the next wait up to four hours so repeated visits cannot monopolise the route.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryDelay {
    pub failures: i64,
    pub base_minutes: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryDelayError {
    FailuresOutsideRange,
    BaseMinutesOutsideRange,
}

impl RetryDelay {
    pub fn evaluate(self) -> Result<i64, RetryDelayError> {
        let Self {
            failures,
            base_minutes,
        } = self;
        if !(1..=6).contains(&failures) {
            return Err(RetryDelayError::FailuresOutsideRange);
        }
        if !(5..=60).contains(&base_minutes) {
            return Err(RetryDelayError::BaseMinutesOutsideRange);
        }
        Ok(std::cmp::min(240, base_minutes * (1 << (failures - 1))))
    }
}

/// A signed handover has a calendar-day retention deadline distinct from the expiry of a pending access code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProofExpiry {
    pub signed_day: i64,
    pub archive_days: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProofExpiryError {
    SignedDayOutsideRange,
    ArchiveDaysOutsideRange,
}

impl ProofExpiry {
    pub fn evaluate(self) -> Result<i64, ProofExpiryError> {
        let Self {
            signed_day,
            archive_days,
        } = self;
        if !(0..=3660).contains(&signed_day) {
            return Err(ProofExpiryError::SignedDayOutsideRange);
        }
        if !(7..=180).contains(&archive_days) {
            return Err(ProofExpiryError::ArchiveDaysOutsideRange);
        }
        Ok(signed_day + archive_days)
    }
}

/// A foot courier traverses the approach in both directions but counts a one-way building detour only once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WalkDistance {
    pub outward_m: i64,
    pub detour_m: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WalkDistanceError {
    OutwardMOutsideRange,
    DetourMOutsideRange,
}

impl WalkDistance {
    pub fn evaluate(self) -> Result<i64, WalkDistanceError> {
        let Self {
            outward_m,
            detour_m,
        } = self;
        if !(0..=3000).contains(&outward_m) {
            return Err(WalkDistanceError::OutwardMOutsideRange);
        }
        if !(0..=1000).contains(&detour_m) {
            return Err(WalkDistanceError::DetourMOutsideRange);
        }
        Ok(2 * outward_m + detour_m)
    }
}

use crate::dispatch::Departure;
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Handover {
    Signed {
        reference: String,
        minute: i64,
        recipient: String,
    },
    Missed {
        reference: String,
        minute: i64,
        next_visit: i64,
    },
}

pub struct CourierRound {
    cargo: BTreeSet<String>,
    misses: std::collections::BTreeMap<String, i64>,
    started: i64,
}

impl CourierRound {
    pub fn unload(trip: Departure) -> Self {
        Self {
            cargo: trip.references.into_iter().collect(),
            misses: Default::default(),
            started: trip.leaves_at,
        }
    }

    pub fn knock(
        &mut self,
        reference: &str,
        minute: i64,
        signature: Option<&str>,
    ) -> Option<Handover> {
        if minute < self.started || !self.cargo.contains(reference) {
            return None;
        }
        if let Some(name) = signature.map(str::trim).filter(|name| !name.is_empty()) {
            self.cargo.remove(reference);
            return Some(Handover::Signed {
                reference: reference.into(),
                minute,
                recipient: name.into(),
            });
        }
        let failures = self.misses.get(reference).copied().unwrap_or_default() + 1;
        let delay = RetryDelay {
            failures,
            base_minutes: 15,
        }
        .evaluate()
        .ok()?;
        self.misses.insert(reference.into(), failures);
        Some(Handover::Missed {
            reference: reference.into(),
            minute,
            next_visit: minute + delay,
        })
    }
}

#[test]
fn signature_closes_a_stop_after_an_unsuccessful_visit() {
    let trip = Departure {
        trailer: "west".into(),
        gate: 3,
        leaves_at: 120,
        references: vec!["R".into()],
    };
    let mut road = CourierRound::unload(trip);
    assert_eq!(
        road.knock("R", 125, None),
        Some(Handover::Missed {
            reference: "R".into(),
            minute: 125,
            next_visit: 140
        })
    );
    assert!(
        matches!(road.knock("R",140,Some(" Ada ")),Some(Handover::Signed { recipient,.. }) if recipient=="Ada")
    );
    assert!(road.knock("R", 141, Some("Ada")).is_none());
}
