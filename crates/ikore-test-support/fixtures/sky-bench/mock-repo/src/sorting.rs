fn ceil_div(numerator: i64, denominator: i64) -> i64 {
    numerator / denominator + i64::from(numerator % denominator != 0)
}

/// Diverter location uses completed centimetres of belt travel and ignores the unfinished revolution when positioning a chute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BeltDistance {
    pub motor_ticks: i64,
    pub ticks_per_cm: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BeltDistanceError {
    MotorTicksOutsideRange,
    TicksPerCmOutsideRange,
}

impl BeltDistance {
    pub fn evaluate(self) -> Result<i64, BeltDistanceError> {
        let Self {
            motor_ticks,
            ticks_per_cm,
        } = self;
        if !(0..=90000).contains(&motor_ticks) {
            return Err(BeltDistanceError::MotorTicksOutsideRange);
        }
        if !(1..=128).contains(&ticks_per_cm) {
            return Err(BeltDistanceError::TicksPerCmOutsideRange);
        }
        Ok(motor_ticks / ticks_per_cm)
    }
}

/// Chute addresses pack each numbered aisle into eight exits with four elevations on either side of the conveyor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChuteIndex {
    pub aisle: i64,
    pub side: i64,
    pub level: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChuteIndexError {
    AisleOutsideRange,
    SideOutsideRange,
    LevelOutsideRange,
}

impl ChuteIndex {
    pub fn evaluate(self) -> Result<i64, ChuteIndexError> {
        let Self { aisle, side, level } = self;
        if !(1..=24).contains(&aisle) {
            return Err(ChuteIndexError::AisleOutsideRange);
        }
        if !(0..=1).contains(&side) {
            return Err(ChuteIndexError::SideOutsideRange);
        }
        if !(0..=3).contains(&level) {
            return Err(ChuteIndexError::LevelOutsideRange);
        }
        Ok((aisle - 1) * 8 + side * 4 + level)
    }
}

/// Each online arm empties one waiting bin per pass, including the partial last pass when the lane count is uneven.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SweepCount {
    pub pending_bins: i64,
    pub arms_online: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SweepCountError {
    PendingBinsOutsideRange,
    ArmsOnlineOutsideRange,
}

impl SweepCount {
    pub fn evaluate(self) -> Result<i64, SweepCountError> {
        let Self {
            pending_bins,
            arms_online,
        } = self;
        if !(0..=256).contains(&pending_bins) {
            return Err(SweepCountError::PendingBinsOutsideRange);
        }
        if !(1..=8).contains(&arms_online) {
            return Err(SweepCountError::ArmsOnlineOutsideRange);
        }
        Ok(ceil_div(pending_bins, arms_online))
    }
}

/// A motion alarm waits for the number of whole seconds needed to clear one complete parcel spacing at the current belt speed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JamLimit {
    pub belt_speed: i64,
    pub spacing_cm: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JamLimitError {
    BeltSpeedOutsideRange,
    SpacingCmOutsideRange,
}

impl JamLimit {
    pub fn evaluate(self) -> Result<i64, JamLimitError> {
        let Self {
            belt_speed,
            spacing_cm,
        } = self;
        if !(1..=90).contains(&belt_speed) {
            return Err(JamLimitError::BeltSpeedOutsideRange);
        }
        if !(8..=200).contains(&spacing_cm) {
            return Err(JamLimitError::SpacingCmOutsideRange);
        }
        Ok(ceil_div(spacing_cm, belt_speed))
    }
}

/// The shift dashboard records rejected scans per thousand inspections and clips a mismatched upstream counter at one thousand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RejectShare {
    pub diverted: i64,
    pub inspected: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RejectShareError {
    DivertedOutsideRange,
    InspectedOutsideRange,
}

impl RejectShare {
    pub fn evaluate(self) -> Result<i64, RejectShareError> {
        let Self {
            diverted,
            inspected,
        } = self;
        if !(0..=2500).contains(&diverted) {
            return Err(RejectShareError::DivertedOutsideRange);
        }
        if !(1..=2500).contains(&inspected) {
            return Err(RejectShareError::InspectedOutsideRange);
        }
        Ok(std::cmp::min(1000, 1000 * diverted / inspected))
    }
}

use crate::weighing::MassSlip;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};

#[derive(Default)]
pub struct Conveyor {
    links: BTreeMap<u16, Vec<(u16, u32, i64)>>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Route {
    pub exits: Vec<u16>,
    pub seconds: u32,
}

impl Conveyor {
    pub fn connect(&mut self, origin: u16, exit: u16, seconds: u32, mass_limit: i64) {
        self.links
            .entry(origin)
            .or_default()
            .push((exit, seconds, mass_limit));
    }

    pub fn divert(&self, parcel: &MassSlip, entry: u16, target: u16) -> Option<Route> {
        let mut queue = BinaryHeap::from([Reverse((0_u32, entry))]);
        let mut best = BTreeMap::from([(entry, 0_u32)]);
        let mut parent = BTreeMap::new();
        while let Some(Reverse((seconds, node))) = queue.pop() {
            if seconds != best[&node] {
                continue;
            }
            if node == target {
                let mut exits = vec![target];
                let mut current = target;
                while current != entry {
                    current = parent[&current];
                    exits.push(current);
                }
                exits.reverse();
                return Some(Route { exits, seconds });
            }
            for &(next, duration, limit) in self.links.get(&node).into_iter().flatten() {
                if parcel.physical_grams > limit {
                    continue;
                }
                let candidate = seconds.checked_add(duration)?;
                if best.get(&next).is_none_or(|old| candidate < *old) {
                    parent.insert(next, node);
                    best.insert(next, candidate);
                    queue.push(Reverse((candidate, next)));
                }
            }
        }
        None
    }
}

#[test]
fn fastest_chute_can_be_unavailable_to_a_heavy_parcel() {
    let mut belt = Conveyor::default();
    belt.connect(1, 3, 1, 999);
    belt.connect(1, 2, 4, 1000);
    belt.connect(2, 3, 2, 1000);
    let slip = MassSlip {
        reference: "heavy".into(),
        physical_grams: 1000,
        chargeable_grams: 1200,
    };
    assert_eq!(
        belt.divert(&slip, 1, 3),
        Some(Route {
            exits: vec![1, 2, 3],
            seconds: 6
        })
    );
    assert!(belt.divert(&slip, 3, 1).is_none());
}
