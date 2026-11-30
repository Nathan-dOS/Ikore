use parcel_clearinghouse::sorting::*;
#[test]
fn belt_distance_worked_example() {
    let request = BeltDistance {
        motor_ticks: 800,
        ticks_per_cm: 16,
    };
    assert_eq!(request.evaluate(), Ok(50));
}

#[test]
fn belt_distance_motor_ticks_lower_limit() {
    let request = BeltDistance {
        motor_ticks: 0,
        ticks_per_cm: 16,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn belt_distance_motor_ticks_upper_limit() {
    let request = BeltDistance {
        motor_ticks: 90000,
        ticks_per_cm: 16,
    };
    assert_eq!(request.evaluate(), Ok(5625));
}

#[test]
fn belt_distance_motor_ticks_below_minimum() {
    let request = BeltDistance {
        motor_ticks: -1,
        ticks_per_cm: 16,
    };
    assert_eq!(
        request.evaluate(),
        Err(BeltDistanceError::MotorTicksOutsideRange)
    );
}

#[test]
fn belt_distance_motor_ticks_above_maximum() {
    let request = BeltDistance {
        motor_ticks: 90001,
        ticks_per_cm: 16,
    };
    assert_eq!(
        request.evaluate(),
        Err(BeltDistanceError::MotorTicksOutsideRange)
    );
}

#[test]
fn belt_distance_ticks_per_cm_lower_limit() {
    let request = BeltDistance {
        motor_ticks: 800,
        ticks_per_cm: 1,
    };
    assert_eq!(request.evaluate(), Ok(800));
}

#[test]
fn belt_distance_ticks_per_cm_upper_limit() {
    let request = BeltDistance {
        motor_ticks: 800,
        ticks_per_cm: 128,
    };
    assert_eq!(request.evaluate(), Ok(6));
}

#[test]
fn belt_distance_ticks_per_cm_below_minimum() {
    let request = BeltDistance {
        motor_ticks: 800,
        ticks_per_cm: 0,
    };
    assert_eq!(
        request.evaluate(),
        Err(BeltDistanceError::TicksPerCmOutsideRange)
    );
}

#[test]
fn belt_distance_ticks_per_cm_above_maximum() {
    let request = BeltDistance {
        motor_ticks: 800,
        ticks_per_cm: 129,
    };
    assert_eq!(
        request.evaluate(),
        Err(BeltDistanceError::TicksPerCmOutsideRange)
    );
}

#[test]
fn chute_index_worked_example() {
    let request = ChuteIndex {
        aisle: 3,
        side: 1,
        level: 2,
    };
    assert_eq!(request.evaluate(), Ok(22));
}

#[test]
fn chute_index_aisle_lower_limit() {
    let request = ChuteIndex {
        aisle: 1,
        side: 1,
        level: 2,
    };
    assert_eq!(request.evaluate(), Ok(6));
}

#[test]
fn chute_index_aisle_upper_limit() {
    let request = ChuteIndex {
        aisle: 24,
        side: 1,
        level: 2,
    };
    assert_eq!(request.evaluate(), Ok(190));
}

#[test]
fn chute_index_aisle_below_minimum() {
    let request = ChuteIndex {
        aisle: 0,
        side: 1,
        level: 2,
    };
    assert_eq!(request.evaluate(), Err(ChuteIndexError::AisleOutsideRange));
}

#[test]
fn chute_index_aisle_above_maximum() {
    let request = ChuteIndex {
        aisle: 25,
        side: 1,
        level: 2,
    };
    assert_eq!(request.evaluate(), Err(ChuteIndexError::AisleOutsideRange));
}

#[test]
fn chute_index_side_lower_limit() {
    let request = ChuteIndex {
        aisle: 3,
        side: 0,
        level: 2,
    };
    assert_eq!(request.evaluate(), Ok(18));
}

#[test]
fn chute_index_side_upper_limit() {
    let request = ChuteIndex {
        aisle: 3,
        side: 1,
        level: 2,
    };
    assert_eq!(request.evaluate(), Ok(22));
}

#[test]
fn chute_index_side_below_minimum() {
    let request = ChuteIndex {
        aisle: 3,
        side: -1,
        level: 2,
    };
    assert_eq!(request.evaluate(), Err(ChuteIndexError::SideOutsideRange));
}

#[test]
fn chute_index_side_above_maximum() {
    let request = ChuteIndex {
        aisle: 3,
        side: 2,
        level: 2,
    };
    assert_eq!(request.evaluate(), Err(ChuteIndexError::SideOutsideRange));
}

#[test]
fn chute_index_level_lower_limit() {
    let request = ChuteIndex {
        aisle: 3,
        side: 1,
        level: 0,
    };
    assert_eq!(request.evaluate(), Ok(20));
}

#[test]
fn chute_index_level_upper_limit() {
    let request = ChuteIndex {
        aisle: 3,
        side: 1,
        level: 3,
    };
    assert_eq!(request.evaluate(), Ok(23));
}

#[test]
fn chute_index_level_below_minimum() {
    let request = ChuteIndex {
        aisle: 3,
        side: 1,
        level: -1,
    };
    assert_eq!(request.evaluate(), Err(ChuteIndexError::LevelOutsideRange));
}

#[test]
fn chute_index_level_above_maximum() {
    let request = ChuteIndex {
        aisle: 3,
        side: 1,
        level: 4,
    };
    assert_eq!(request.evaluate(), Err(ChuteIndexError::LevelOutsideRange));
}

#[test]
fn sweep_count_worked_example() {
    let request = SweepCount {
        pending_bins: 17,
        arms_online: 4,
    };
    assert_eq!(request.evaluate(), Ok(5));
}

#[test]
fn sweep_count_pending_bins_lower_limit() {
    let request = SweepCount {
        pending_bins: 0,
        arms_online: 4,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn sweep_count_pending_bins_upper_limit() {
    let request = SweepCount {
        pending_bins: 256,
        arms_online: 4,
    };
    assert_eq!(request.evaluate(), Ok(64));
}

#[test]
fn sweep_count_pending_bins_below_minimum() {
    let request = SweepCount {
        pending_bins: -1,
        arms_online: 4,
    };
    assert_eq!(
        request.evaluate(),
        Err(SweepCountError::PendingBinsOutsideRange)
    );
}

#[test]
fn sweep_count_pending_bins_above_maximum() {
    let request = SweepCount {
        pending_bins: 257,
        arms_online: 4,
    };
    assert_eq!(
        request.evaluate(),
        Err(SweepCountError::PendingBinsOutsideRange)
    );
}

#[test]
fn sweep_count_arms_online_lower_limit() {
    let request = SweepCount {
        pending_bins: 17,
        arms_online: 1,
    };
    assert_eq!(request.evaluate(), Ok(17));
}

#[test]
fn sweep_count_arms_online_upper_limit() {
    let request = SweepCount {
        pending_bins: 17,
        arms_online: 8,
    };
    assert_eq!(request.evaluate(), Ok(3));
}

#[test]
fn sweep_count_arms_online_below_minimum() {
    let request = SweepCount {
        pending_bins: 17,
        arms_online: 0,
    };
    assert_eq!(
        request.evaluate(),
        Err(SweepCountError::ArmsOnlineOutsideRange)
    );
}

#[test]
fn sweep_count_arms_online_above_maximum() {
    let request = SweepCount {
        pending_bins: 17,
        arms_online: 9,
    };
    assert_eq!(
        request.evaluate(),
        Err(SweepCountError::ArmsOnlineOutsideRange)
    );
}

#[test]
fn jam_limit_worked_example() {
    let request = JamLimit {
        belt_speed: 20,
        spacing_cm: 85,
    };
    assert_eq!(request.evaluate(), Ok(5));
}

#[test]
fn jam_limit_belt_speed_lower_limit() {
    let request = JamLimit {
        belt_speed: 1,
        spacing_cm: 85,
    };
    assert_eq!(request.evaluate(), Ok(85));
}

#[test]
fn jam_limit_belt_speed_upper_limit() {
    let request = JamLimit {
        belt_speed: 90,
        spacing_cm: 85,
    };
    assert_eq!(request.evaluate(), Ok(1));
}

#[test]
fn jam_limit_belt_speed_below_minimum() {
    let request = JamLimit {
        belt_speed: 0,
        spacing_cm: 85,
    };
    assert_eq!(
        request.evaluate(),
        Err(JamLimitError::BeltSpeedOutsideRange)
    );
}

#[test]
fn jam_limit_belt_speed_above_maximum() {
    let request = JamLimit {
        belt_speed: 91,
        spacing_cm: 85,
    };
    assert_eq!(
        request.evaluate(),
        Err(JamLimitError::BeltSpeedOutsideRange)
    );
}

#[test]
fn jam_limit_spacing_cm_lower_limit() {
    let request = JamLimit {
        belt_speed: 20,
        spacing_cm: 8,
    };
    assert_eq!(request.evaluate(), Ok(1));
}

#[test]
fn jam_limit_spacing_cm_upper_limit() {
    let request = JamLimit {
        belt_speed: 20,
        spacing_cm: 200,
    };
    assert_eq!(request.evaluate(), Ok(10));
}

#[test]
fn jam_limit_spacing_cm_below_minimum() {
    let request = JamLimit {
        belt_speed: 20,
        spacing_cm: 7,
    };
    assert_eq!(
        request.evaluate(),
        Err(JamLimitError::SpacingCmOutsideRange)
    );
}

#[test]
fn jam_limit_spacing_cm_above_maximum() {
    let request = JamLimit {
        belt_speed: 20,
        spacing_cm: 201,
    };
    assert_eq!(
        request.evaluate(),
        Err(JamLimitError::SpacingCmOutsideRange)
    );
}

#[test]
fn reject_share_worked_example() {
    let request = RejectShare {
        diverted: 15,
        inspected: 200,
    };
    assert_eq!(request.evaluate(), Ok(75));
}

#[test]
fn reject_share_diverted_lower_limit() {
    let request = RejectShare {
        diverted: 0,
        inspected: 200,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn reject_share_diverted_upper_limit() {
    let request = RejectShare {
        diverted: 2500,
        inspected: 200,
    };
    assert_eq!(request.evaluate(), Ok(1000));
}

#[test]
fn reject_share_diverted_below_minimum() {
    let request = RejectShare {
        diverted: -1,
        inspected: 200,
    };
    assert_eq!(
        request.evaluate(),
        Err(RejectShareError::DivertedOutsideRange)
    );
}

#[test]
fn reject_share_diverted_above_maximum() {
    let request = RejectShare {
        diverted: 2501,
        inspected: 200,
    };
    assert_eq!(
        request.evaluate(),
        Err(RejectShareError::DivertedOutsideRange)
    );
}

#[test]
fn reject_share_inspected_lower_limit() {
    let request = RejectShare {
        diverted: 15,
        inspected: 1,
    };
    assert_eq!(request.evaluate(), Ok(1000));
}

#[test]
fn reject_share_inspected_upper_limit() {
    let request = RejectShare {
        diverted: 15,
        inspected: 2500,
    };
    assert_eq!(request.evaluate(), Ok(6));
}

#[test]
fn reject_share_inspected_below_minimum() {
    let request = RejectShare {
        diverted: 15,
        inspected: 0,
    };
    assert_eq!(
        request.evaluate(),
        Err(RejectShareError::InspectedOutsideRange)
    );
}

#[test]
fn reject_share_inspected_above_maximum() {
    let request = RejectShare {
        diverted: 15,
        inspected: 2501,
    };
    assert_eq!(
        request.evaluate(),
        Err(RejectShareError::InspectedOutsideRange)
    );
}
