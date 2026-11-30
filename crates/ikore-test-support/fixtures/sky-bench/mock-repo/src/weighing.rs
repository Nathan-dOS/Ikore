fn ceil_div(numerator: i64, denominator: i64) -> i64 {
    numerator / denominator + i64::from(numerator % denominator != 0)
}

/// A load cell subtracts the removable tray before reporting grams and clamps a negative difference to zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetMass {
    pub gross_grams: i64,
    pub tare_grams: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetMassError {
    GrossGramsOutsideRange,
    TareGramsOutsideRange,
}

impl NetMass {
    pub fn evaluate(self) -> Result<i64, NetMassError> {
        let Self {
            gross_grams,
            tare_grams,
        } = self;
        if !(1..=70000).contains(&gross_grams) {
            return Err(NetMassError::GrossGramsOutsideRange);
        }
        if !(0..=5000).contains(&tare_grams) {
            return Err(NetMassError::TareGramsOutsideRange);
        }
        Ok(std::cmp::max(0, gross_grams - tare_grams))
    }
}

/// Dimensional mass divides the carton volume in cubic centimetres by five and rounds upward to integral grams.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DimensionalMass {
    pub length_cm: i64,
    pub width_cm: i64,
    pub height_cm: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DimensionalMassError {
    LengthCmOutsideRange,
    WidthCmOutsideRange,
    HeightCmOutsideRange,
}

impl DimensionalMass {
    pub fn evaluate(self) -> Result<i64, DimensionalMassError> {
        let Self {
            length_cm,
            width_cm,
            height_cm,
        } = self;
        if !(1..=180).contains(&length_cm) {
            return Err(DimensionalMassError::LengthCmOutsideRange);
        }
        if !(1..=150).contains(&width_cm) {
            return Err(DimensionalMassError::WidthCmOutsideRange);
        }
        if !(1..=120).contains(&height_cm) {
            return Err(DimensionalMassError::HeightCmOutsideRange);
        }
        Ok(ceil_div(length_cm * width_cm * height_cm, 5))
    }
}

/// The scale head sends an integer tick count rounded toward the heavier reading whenever a platform sample falls between ticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScaleTicks {
    pub raw_grams: i64,
    pub resolution: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScaleTicksError {
    RawGramsOutsideRange,
    ResolutionOutsideRange,
}

impl ScaleTicks {
    pub fn evaluate(self) -> Result<i64, ScaleTicksError> {
        let Self {
            raw_grams,
            resolution,
        } = self;
        if !(0..=70000).contains(&raw_grams) {
            return Err(ScaleTicksError::RawGramsOutsideRange);
        }
        if !(1..=50).contains(&resolution) {
            return Err(ScaleTicksError::ResolutionOutsideRange);
        }
        Ok(ceil_div(raw_grams, resolution))
    }
}

/// Calibration compares two positive reference readings using absolute distance so a downward drift raises the same warning as an upward drift.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DriftBand {
    pub last_check: i64,
    pub current_check: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriftBandError {
    LastCheckOutsideRange,
    CurrentCheckOutsideRange,
}

impl DriftBand {
    pub fn evaluate(self) -> Result<i64, DriftBandError> {
        let Self {
            last_check,
            current_check,
        } = self;
        if !(1..=50000).contains(&last_check) {
            return Err(DriftBandError::LastCheckOutsideRange);
        }
        if !(1..=50000).contains(&current_check) {
            return Err(DriftBandError::CurrentCheckOutsideRange);
        }
        Ok(i64::abs(current_check - last_check))
    }
}

/// A sampling window reports how many votes toward a strict majority are available after the missing observations have been removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SampleQuorum {
    pub requested: i64,
    pub missing: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleQuorumError {
    RequestedOutsideRange,
    MissingOutsideRange,
}

impl SampleQuorum {
    pub fn evaluate(self) -> Result<i64, SampleQuorumError> {
        let Self { requested, missing } = self;
        if !(3..=31).contains(&requested) {
            return Err(SampleQuorumError::RequestedOutsideRange);
        }
        if !(0..=31).contains(&missing) {
            return Err(SampleQuorumError::MissingOutsideRange);
        }
        Ok(std::cmp::min(
            std::cmp::max(0, requested - missing),
            requested / 2 + 1,
        ))
    }
}

macro_rules! near_median {
    ($sample:expr, $middle:expr) => {
        $sample.abs_diff($middle) <= 5
    };
}

use crate::intake::Booking;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MassSlip {
    pub reference: String,
    pub physical_grams: i64,
    pub chargeable_grams: i64,
}

pub fn certify(
    booking: &Booking,
    samples: &[i64],
    tare: i64,
    dimensions: [i64; 3],
) -> Option<MassSlip> {
    if samples.len() < 3 || samples.len() > 31 || samples.len() % 2 == 0 {
        return None;
    }
    let mut platform = samples.to_owned();
    platform.sort_unstable();
    let middle = platform[platform.len() / 2];
    let stable = platform.iter().filter(|r| near_median!(r, middle)).count();
    if stable <= platform.len() / 2 {
        return None;
    }
    let physical = NetMass {
        gross_grams: middle,
        tare_grams: tare,
    }
    .evaluate()
    .ok()?;
    let [length_cm, width_cm, height_cm] = dimensions;
    let volume = DimensionalMass {
        length_cm,
        width_cm,
        height_cm,
    }
    .evaluate()
    .ok()?;
    Some(MassSlip {
        reference: booking.reference.clone(),
        physical_grams: physical,
        chargeable_grams: volume.max(physical),
    })
}

#[test]
fn median_certificate_ignores_one_vibrating_sample() {
    let booking = crate::intake::CollectionDesk::default()
        .reserve("R17", "Garden", 8, 10)
        .unwrap();
    let stable = certify(&booking, &[1198, 1200, 2000], 200, [10, 10, 10]).unwrap();
    assert_eq!(stable.physical_grams, 1000);
    assert_eq!(stable.reference, "R17");
    assert!(certify(&booking, &[100, 200, 300], 0, [10, 10, 10]).is_none());
}
