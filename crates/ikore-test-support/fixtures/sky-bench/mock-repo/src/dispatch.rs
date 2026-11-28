fn ceil_div(numerator: i64, denominator: i64) -> i64 {
    numerator / denominator + i64::from(numerator % denominator != 0)
}

/// The loading gate closes before its booked departure by the configured safety interval measured in whole minutes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GateCloses {
    pub departure_minute: i64,
    pub safety_minutes: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateClosesError {
    DepartureMinuteOutsideRange,
    SafetyMinutesOutsideRange,
}

impl GateCloses {
    pub fn evaluate(self) -> Result<i64, GateClosesError> {
        let Self {
            departure_minute,
            safety_minutes,
        } = self;
        if !(20..=2880).contains(&departure_minute) {
            return Err(GateClosesError::DepartureMinuteOutsideRange);
        }
        if !(1..=20).contains(&safety_minutes) {
            return Err(GateClosesError::SafetyMinutesOutsideRange);
        }
        Ok(departure_minute - safety_minutes)
    }
}

/// Unfinished trailer capacity still requires a booked vehicle when estimating the yard departures for a pallet manifest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrailerLoads {
    pub pallets: i64,
    pub trailer_slots: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrailerLoadsError {
    PalletsOutsideRange,
    TrailerSlotsOutsideRange,
}

impl TrailerLoads {
    pub fn evaluate(self) -> Result<i64, TrailerLoadsError> {
        let Self {
            pallets,
            trailer_slots,
        } = self;
        if !(0..=480).contains(&pallets) {
            return Err(TrailerLoadsError::PalletsOutsideRange);
        }
        if !(1..=48).contains(&trailer_slots) {
            return Err(TrailerLoadsError::TrailerSlotsOutsideRange);
        }
        Ok(ceil_div(pallets, trailer_slots))
    }
}

/// An axle report keeps a negative margin visible so an overloaded vehicle is distinguishable from one sitting exactly at its limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AxleMargin {
    pub limit_kg: i64,
    pub gross_kg: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AxleMarginError {
    LimitKgOutsideRange,
    GrossKgOutsideRange,
}

impl AxleMargin {
    pub fn evaluate(self) -> Result<i64, AxleMarginError> {
        let Self { limit_kg, gross_kg } = self;
        if !(1000..=24000).contains(&limit_kg) {
            return Err(AxleMarginError::LimitKgOutsideRange);
        }
        if !(0..=30000).contains(&gross_kg) {
            return Err(AxleMarginError::GrossKgOutsideRange);
        }
        Ok(limit_kg - gross_kg)
    }
}

/// The yard rotates through twelve loading positions and skips closed neighbours before returning to the first marked bay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DockRotation {
    pub previous_dock: i64,
    pub closures: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockRotationError {
    PreviousDockOutsideRange,
    ClosuresOutsideRange,
}

impl DockRotation {
    pub fn evaluate(self) -> Result<i64, DockRotationError> {
        let Self {
            previous_dock,
            closures,
        } = self;
        if !(0..=11).contains(&previous_dock) {
            return Err(DockRotationError::PreviousDockOutsideRange);
        }
        if !(0..=10).contains(&closures) {
            return Err(DockRotationError::ClosuresOutsideRange);
        }
        Ok((previous_dock + closures + 1) % 12)
    }
}

/// The linehaul planner rounds driving time upward before adding scheduled pauses to the departure estimate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinehaulMinutes {
    pub route_km: i64,
    pub cruise_kph: i64,
    pub break_minutes: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinehaulMinutesError {
    RouteKmOutsideRange,
    CruiseKphOutsideRange,
    BreakMinutesOutsideRange,
}

impl LinehaulMinutes {
    pub fn evaluate(self) -> Result<i64, LinehaulMinutesError> {
        let Self {
            route_km,
            cruise_kph,
            break_minutes,
        } = self;
        if !(1..=2500).contains(&route_km) {
            return Err(LinehaulMinutesError::RouteKmOutsideRange);
        }
        if !(15..=100).contains(&cruise_kph) {
            return Err(LinehaulMinutesError::CruiseKphOutsideRange);
        }
        if !(0..=180).contains(&break_minutes) {
            return Err(LinehaulMinutesError::BreakMinutesOutsideRange);
        }
        Ok(ceil_div(route_km * 60, cruise_kph) + break_minutes)
    }
}

use crate::packing::PackedCarton;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Departure {
    pub trailer: String,
    pub gate: u16,
    pub leaves_at: i64,
    pub references: Vec<String>,
}

#[derive(Default)]
pub struct Yard {
    calendar: BTreeMap<(u16, i64), Departure>,
}

impl Yard {
    pub fn book(
        &mut self,
        trailer: &str,
        gate: u16,
        leaves_at: i64,
        load: &[PackedCarton],
    ) -> Option<&Departure> {
        let closes = GateCloses {
            departure_minute: leaves_at,
            safety_minutes: 15,
        }
        .evaluate()
        .ok()?;
        let occupied = self
            .calendar
            .range((gate, closes + 1)..=(gate, leaves_at + 14))
            .next()
            .is_some();
        if occupied || load.is_empty() || self.calendar.values().any(|trip| trip.trailer == trailer)
        {
            return None;
        }
        let mut references = Vec::new();
        for carton in load {
            for label in &carton.references {
                if references.contains(label) {
                    return None;
                }
                references.push(label.clone());
            }
        }
        let trip = Departure {
            trailer: trailer.into(),
            gate,
            leaves_at,
            references,
        };
        Some(self.calendar.entry((gate, leaves_at)).or_insert(trip))
    }

    pub fn release(&mut self, gate: u16, minute: i64) -> Vec<Departure> {
        let keys: Vec<_> = self
            .calendar
            .range((gate, i64::MIN)..=(gate, minute))
            .map(|(key, _)| *key)
            .collect();
        keys.into_iter()
            .filter_map(|key| self.calendar.remove(&key))
            .collect()
    }
}

#[test]
fn gate_reopens_exactly_a_quarter_hour_later() {
    let mut yard = Yard::default();
    let load = [PackedCarton {
        number: 0,
        references: vec!["parcel".into()],
        net_grams: 100,
        unused_litres: 2,
    }];
    yard.book("east", 2, 120, &load).unwrap();
    assert!(yard.book("west", 2, 134, &load).is_none());
    yard.book("west", 2, 135, &load).unwrap();
    assert_eq!(yard.release(2, 120)[0].trailer, "east");
}
