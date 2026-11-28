use parcel_clearinghouse::weighing::*;
#[test]
fn net_mass_worked_example() {
    let request = NetMass {
        gross_grams: 1300,
        tare_grams: 200,
    };
    assert_eq!(request.evaluate(), Ok(1100));
}

#[test]
fn net_mass_gross_grams_lower_limit() {
    let request = NetMass {
        gross_grams: 1,
        tare_grams: 200,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn net_mass_gross_grams_upper_limit() {
    let request = NetMass {
        gross_grams: 70000,
        tare_grams: 200,
    };
    assert_eq!(request.evaluate(), Ok(69800));
}

#[test]
fn net_mass_gross_grams_below_minimum() {
    let request = NetMass {
        gross_grams: 0,
        tare_grams: 200,
    };
    assert_eq!(
        request.evaluate(),
        Err(NetMassError::GrossGramsOutsideRange)
    );
}

#[test]
fn net_mass_gross_grams_above_maximum() {
    let request = NetMass {
        gross_grams: 70001,
        tare_grams: 200,
    };
    assert_eq!(
        request.evaluate(),
        Err(NetMassError::GrossGramsOutsideRange)
    );
}

#[test]
fn net_mass_tare_grams_lower_limit() {
    let request = NetMass {
        gross_grams: 1300,
        tare_grams: 0,
    };
    assert_eq!(request.evaluate(), Ok(1300));
}

#[test]
fn net_mass_tare_grams_upper_limit() {
    let request = NetMass {
        gross_grams: 1300,
        tare_grams: 5000,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn net_mass_tare_grams_below_minimum() {
    let request = NetMass {
        gross_grams: 1300,
        tare_grams: -1,
    };
    assert_eq!(request.evaluate(), Err(NetMassError::TareGramsOutsideRange));
}

#[test]
fn net_mass_tare_grams_above_maximum() {
    let request = NetMass {
        gross_grams: 1300,
        tare_grams: 5001,
    };
    assert_eq!(request.evaluate(), Err(NetMassError::TareGramsOutsideRange));
}

#[test]
fn dimensional_mass_worked_example() {
    let request = DimensionalMass {
        length_cm: 50,
        width_cm: 30,
        height_cm: 20,
    };
    assert_eq!(request.evaluate(), Ok(6000));
}

#[test]
fn dimensional_mass_length_cm_lower_limit() {
    let request = DimensionalMass {
        length_cm: 1,
        width_cm: 30,
        height_cm: 20,
    };
    assert_eq!(request.evaluate(), Ok(120));
}

#[test]
fn dimensional_mass_length_cm_upper_limit() {
    let request = DimensionalMass {
        length_cm: 180,
        width_cm: 30,
        height_cm: 20,
    };
    assert_eq!(request.evaluate(), Ok(21600));
}

#[test]
fn dimensional_mass_length_cm_below_minimum() {
    let request = DimensionalMass {
        length_cm: 0,
        width_cm: 30,
        height_cm: 20,
    };
    assert_eq!(
        request.evaluate(),
        Err(DimensionalMassError::LengthCmOutsideRange)
    );
}

#[test]
fn dimensional_mass_length_cm_above_maximum() {
    let request = DimensionalMass {
        length_cm: 181,
        width_cm: 30,
        height_cm: 20,
    };
    assert_eq!(
        request.evaluate(),
        Err(DimensionalMassError::LengthCmOutsideRange)
    );
}

#[test]
fn dimensional_mass_width_cm_lower_limit() {
    let request = DimensionalMass {
        length_cm: 50,
        width_cm: 1,
        height_cm: 20,
    };
    assert_eq!(request.evaluate(), Ok(200));
}

#[test]
fn dimensional_mass_width_cm_upper_limit() {
    let request = DimensionalMass {
        length_cm: 50,
        width_cm: 150,
        height_cm: 20,
    };
    assert_eq!(request.evaluate(), Ok(30000));
}

#[test]
fn dimensional_mass_width_cm_below_minimum() {
    let request = DimensionalMass {
        length_cm: 50,
        width_cm: 0,
        height_cm: 20,
    };
    assert_eq!(
        request.evaluate(),
        Err(DimensionalMassError::WidthCmOutsideRange)
    );
}

#[test]
fn dimensional_mass_width_cm_above_maximum() {
    let request = DimensionalMass {
        length_cm: 50,
        width_cm: 151,
        height_cm: 20,
    };
    assert_eq!(
        request.evaluate(),
        Err(DimensionalMassError::WidthCmOutsideRange)
    );
}

#[test]
fn dimensional_mass_height_cm_lower_limit() {
    let request = DimensionalMass {
        length_cm: 50,
        width_cm: 30,
        height_cm: 1,
    };
    assert_eq!(request.evaluate(), Ok(300));
}

#[test]
fn dimensional_mass_height_cm_upper_limit() {
    let request = DimensionalMass {
        length_cm: 50,
        width_cm: 30,
        height_cm: 120,
    };
    assert_eq!(request.evaluate(), Ok(36000));
}

#[test]
fn dimensional_mass_height_cm_below_minimum() {
    let request = DimensionalMass {
        length_cm: 50,
        width_cm: 30,
        height_cm: 0,
    };
    assert_eq!(
        request.evaluate(),
        Err(DimensionalMassError::HeightCmOutsideRange)
    );
}

#[test]
fn dimensional_mass_height_cm_above_maximum() {
    let request = DimensionalMass {
        length_cm: 50,
        width_cm: 30,
        height_cm: 121,
    };
    assert_eq!(
        request.evaluate(),
        Err(DimensionalMassError::HeightCmOutsideRange)
    );
}

#[test]
fn scale_ticks_worked_example() {
    let request = ScaleTicks {
        raw_grams: 137,
        resolution: 10,
    };
    assert_eq!(request.evaluate(), Ok(14));
}

#[test]
fn scale_ticks_raw_grams_lower_limit() {
    let request = ScaleTicks {
        raw_grams: 0,
        resolution: 10,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn scale_ticks_raw_grams_upper_limit() {
    let request = ScaleTicks {
        raw_grams: 70000,
        resolution: 10,
    };
    assert_eq!(request.evaluate(), Ok(7000));
}

#[test]
fn scale_ticks_raw_grams_below_minimum() {
    let request = ScaleTicks {
        raw_grams: -1,
        resolution: 10,
    };
    assert_eq!(
        request.evaluate(),
        Err(ScaleTicksError::RawGramsOutsideRange)
    );
}

#[test]
fn scale_ticks_raw_grams_above_maximum() {
    let request = ScaleTicks {
        raw_grams: 70001,
        resolution: 10,
    };
    assert_eq!(
        request.evaluate(),
        Err(ScaleTicksError::RawGramsOutsideRange)
    );
}

#[test]
fn scale_ticks_resolution_lower_limit() {
    let request = ScaleTicks {
        raw_grams: 137,
        resolution: 1,
    };
    assert_eq!(request.evaluate(), Ok(137));
}

#[test]
fn scale_ticks_resolution_upper_limit() {
    let request = ScaleTicks {
        raw_grams: 137,
        resolution: 50,
    };
    assert_eq!(request.evaluate(), Ok(3));
}

#[test]
fn scale_ticks_resolution_below_minimum() {
    let request = ScaleTicks {
        raw_grams: 137,
        resolution: 0,
    };
    assert_eq!(
        request.evaluate(),
        Err(ScaleTicksError::ResolutionOutsideRange)
    );
}

#[test]
fn scale_ticks_resolution_above_maximum() {
    let request = ScaleTicks {
        raw_grams: 137,
        resolution: 51,
    };
    assert_eq!(
        request.evaluate(),
        Err(ScaleTicksError::ResolutionOutsideRange)
    );
}

#[test]
fn drift_band_worked_example() {
    let request = DriftBand {
        last_check: 980,
        current_check: 1000,
    };
    assert_eq!(request.evaluate(), Ok(20));
}

#[test]
fn drift_band_last_check_lower_limit() {
    let request = DriftBand {
        last_check: 1,
        current_check: 1000,
    };
    assert_eq!(request.evaluate(), Ok(999));
}

#[test]
fn drift_band_last_check_upper_limit() {
    let request = DriftBand {
        last_check: 50000,
        current_check: 1000,
    };
    assert_eq!(request.evaluate(), Ok(49000));
}

#[test]
fn drift_band_last_check_below_minimum() {
    let request = DriftBand {
        last_check: 0,
        current_check: 1000,
    };
    assert_eq!(
        request.evaluate(),
        Err(DriftBandError::LastCheckOutsideRange)
    );
}

#[test]
fn drift_band_last_check_above_maximum() {
    let request = DriftBand {
        last_check: 50001,
        current_check: 1000,
    };
    assert_eq!(
        request.evaluate(),
        Err(DriftBandError::LastCheckOutsideRange)
    );
}

#[test]
fn drift_band_current_check_lower_limit() {
    let request = DriftBand {
        last_check: 980,
        current_check: 1,
    };
    assert_eq!(request.evaluate(), Ok(979));
}

#[test]
fn drift_band_current_check_upper_limit() {
    let request = DriftBand {
        last_check: 980,
        current_check: 50000,
    };
    assert_eq!(request.evaluate(), Ok(49020));
}

#[test]
fn drift_band_current_check_below_minimum() {
    let request = DriftBand {
        last_check: 980,
        current_check: 0,
    };
    assert_eq!(
        request.evaluate(),
        Err(DriftBandError::CurrentCheckOutsideRange)
    );
}

#[test]
fn drift_band_current_check_above_maximum() {
    let request = DriftBand {
        last_check: 980,
        current_check: 50001,
    };
    assert_eq!(
        request.evaluate(),
        Err(DriftBandError::CurrentCheckOutsideRange)
    );
}

#[test]
fn sample_quorum_worked_example() {
    let request = SampleQuorum {
        requested: 11,
        missing: 3,
    };
    assert_eq!(request.evaluate(), Ok(6));
}

#[test]
fn sample_quorum_requested_lower_limit() {
    let request = SampleQuorum {
        requested: 3,
        missing: 3,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn sample_quorum_requested_upper_limit() {
    let request = SampleQuorum {
        requested: 31,
        missing: 3,
    };
    assert_eq!(request.evaluate(), Ok(16));
}

#[test]
fn sample_quorum_requested_below_minimum() {
    let request = SampleQuorum {
        requested: 2,
        missing: 3,
    };
    assert_eq!(
        request.evaluate(),
        Err(SampleQuorumError::RequestedOutsideRange)
    );
}

#[test]
fn sample_quorum_requested_above_maximum() {
    let request = SampleQuorum {
        requested: 32,
        missing: 3,
    };
    assert_eq!(
        request.evaluate(),
        Err(SampleQuorumError::RequestedOutsideRange)
    );
}

#[test]
fn sample_quorum_missing_lower_limit() {
    let request = SampleQuorum {
        requested: 11,
        missing: 0,
    };
    assert_eq!(request.evaluate(), Ok(6));
}

#[test]
fn sample_quorum_missing_upper_limit() {
    let request = SampleQuorum {
        requested: 11,
        missing: 31,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn sample_quorum_missing_below_minimum() {
    let request = SampleQuorum {
        requested: 11,
        missing: -1,
    };
    assert_eq!(
        request.evaluate(),
        Err(SampleQuorumError::MissingOutsideRange)
    );
}

#[test]
fn sample_quorum_missing_above_maximum() {
    let request = SampleQuorum {
        requested: 11,
        missing: 32,
    };
    assert_eq!(
        request.evaluate(),
        Err(SampleQuorumError::MissingOutsideRange)
    );
}
