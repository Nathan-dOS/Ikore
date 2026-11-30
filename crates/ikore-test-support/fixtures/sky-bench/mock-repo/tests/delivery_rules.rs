use parcel_clearinghouse::delivery::*;
#[test]
fn arrival_window_worked_example() {
    let request = ArrivalWindow {
        slot_start: 600,
        grace_minutes: 15,
        travel_minutes: 30,
    };
    assert_eq!(request.evaluate(), Ok(645));
}

#[test]
fn arrival_window_slot_start_lower_limit() {
    let request = ArrivalWindow {
        slot_start: 0,
        grace_minutes: 15,
        travel_minutes: 30,
    };
    assert_eq!(request.evaluate(), Ok(45));
}

#[test]
fn arrival_window_slot_start_upper_limit() {
    let request = ArrivalWindow {
        slot_start: 1439,
        grace_minutes: 15,
        travel_minutes: 30,
    };
    assert_eq!(request.evaluate(), Ok(1484));
}

#[test]
fn arrival_window_slot_start_below_minimum() {
    let request = ArrivalWindow {
        slot_start: -1,
        grace_minutes: 15,
        travel_minutes: 30,
    };
    assert_eq!(
        request.evaluate(),
        Err(ArrivalWindowError::SlotStartOutsideRange)
    );
}

#[test]
fn arrival_window_slot_start_above_maximum() {
    let request = ArrivalWindow {
        slot_start: 1440,
        grace_minutes: 15,
        travel_minutes: 30,
    };
    assert_eq!(
        request.evaluate(),
        Err(ArrivalWindowError::SlotStartOutsideRange)
    );
}

#[test]
fn arrival_window_grace_minutes_lower_limit() {
    let request = ArrivalWindow {
        slot_start: 600,
        grace_minutes: 0,
        travel_minutes: 30,
    };
    assert_eq!(request.evaluate(), Ok(630));
}

#[test]
fn arrival_window_grace_minutes_upper_limit() {
    let request = ArrivalWindow {
        slot_start: 600,
        grace_minutes: 45,
        travel_minutes: 30,
    };
    assert_eq!(request.evaluate(), Ok(675));
}

#[test]
fn arrival_window_grace_minutes_below_minimum() {
    let request = ArrivalWindow {
        slot_start: 600,
        grace_minutes: -1,
        travel_minutes: 30,
    };
    assert_eq!(
        request.evaluate(),
        Err(ArrivalWindowError::GraceMinutesOutsideRange)
    );
}

#[test]
fn arrival_window_grace_minutes_above_maximum() {
    let request = ArrivalWindow {
        slot_start: 600,
        grace_minutes: 46,
        travel_minutes: 30,
    };
    assert_eq!(
        request.evaluate(),
        Err(ArrivalWindowError::GraceMinutesOutsideRange)
    );
}

#[test]
fn arrival_window_travel_minutes_lower_limit() {
    let request = ArrivalWindow {
        slot_start: 600,
        grace_minutes: 15,
        travel_minutes: 0,
    };
    assert_eq!(request.evaluate(), Ok(615));
}

#[test]
fn arrival_window_travel_minutes_upper_limit() {
    let request = ArrivalWindow {
        slot_start: 600,
        grace_minutes: 15,
        travel_minutes: 300,
    };
    assert_eq!(request.evaluate(), Ok(915));
}

#[test]
fn arrival_window_travel_minutes_below_minimum() {
    let request = ArrivalWindow {
        slot_start: 600,
        grace_minutes: 15,
        travel_minutes: -1,
    };
    assert_eq!(
        request.evaluate(),
        Err(ArrivalWindowError::TravelMinutesOutsideRange)
    );
}

#[test]
fn arrival_window_travel_minutes_above_maximum() {
    let request = ArrivalWindow {
        slot_start: 600,
        grace_minutes: 15,
        travel_minutes: 301,
    };
    assert_eq!(
        request.evaluate(),
        Err(ArrivalWindowError::TravelMinutesOutsideRange)
    );
}

#[test]
fn locker_pin_worked_example() {
    let request = LockerPin {
        route_id: 11,
        stop_id: 7,
        salt: 9,
    };
    assert_eq!(request.evaluate(), Ok(577));
}

#[test]
fn locker_pin_route_id_lower_limit() {
    let request = LockerPin {
        route_id: 1,
        stop_id: 7,
        salt: 9,
    };
    assert_eq!(request.evaluate(), Ok(207));
}

#[test]
fn locker_pin_route_id_upper_limit() {
    let request = LockerPin {
        route_id: 9999,
        stop_id: 7,
        salt: 9,
    };
    assert_eq!(request.evaluate(), Ok(133));
}

#[test]
fn locker_pin_route_id_below_minimum() {
    let request = LockerPin {
        route_id: 0,
        stop_id: 7,
        salt: 9,
    };
    assert_eq!(request.evaluate(), Err(LockerPinError::RouteIdOutsideRange));
}

#[test]
fn locker_pin_route_id_above_maximum() {
    let request = LockerPin {
        route_id: 10000,
        stop_id: 7,
        salt: 9,
    };
    assert_eq!(request.evaluate(), Err(LockerPinError::RouteIdOutsideRange));
}

#[test]
fn locker_pin_stop_id_lower_limit() {
    let request = LockerPin {
        route_id: 11,
        stop_id: 1,
        salt: 9,
    };
    assert_eq!(request.evaluate(), Ok(439));
}

#[test]
fn locker_pin_stop_id_upper_limit() {
    let request = LockerPin {
        route_id: 11,
        stop_id: 500,
        salt: 9,
    };
    assert_eq!(request.evaluate(), Ok(1916));
}

#[test]
fn locker_pin_stop_id_below_minimum() {
    let request = LockerPin {
        route_id: 11,
        stop_id: 0,
        salt: 9,
    };
    assert_eq!(request.evaluate(), Err(LockerPinError::StopIdOutsideRange));
}

#[test]
fn locker_pin_stop_id_above_maximum() {
    let request = LockerPin {
        route_id: 11,
        stop_id: 501,
        salt: 9,
    };
    assert_eq!(request.evaluate(), Err(LockerPinError::StopIdOutsideRange));
}

#[test]
fn locker_pin_salt_lower_limit() {
    let request = LockerPin {
        route_id: 11,
        stop_id: 7,
        salt: 0,
    };
    assert_eq!(request.evaluate(), Ok(568));
}

#[test]
fn locker_pin_salt_upper_limit() {
    let request = LockerPin {
        route_id: 11,
        stop_id: 7,
        salt: 9999,
    };
    assert_eq!(request.evaluate(), Ok(567));
}

#[test]
fn locker_pin_salt_below_minimum() {
    let request = LockerPin {
        route_id: 11,
        stop_id: 7,
        salt: -1,
    };
    assert_eq!(request.evaluate(), Err(LockerPinError::SaltOutsideRange));
}

#[test]
fn locker_pin_salt_above_maximum() {
    let request = LockerPin {
        route_id: 11,
        stop_id: 7,
        salt: 10000,
    };
    assert_eq!(request.evaluate(), Err(LockerPinError::SaltOutsideRange));
}

#[test]
fn retry_delay_worked_example() {
    let request = RetryDelay {
        failures: 3,
        base_minutes: 10,
    };
    assert_eq!(request.evaluate(), Ok(40));
}

#[test]
fn retry_delay_failures_lower_limit() {
    let request = RetryDelay {
        failures: 1,
        base_minutes: 10,
    };
    assert_eq!(request.evaluate(), Ok(10));
}

#[test]
fn retry_delay_failures_upper_limit() {
    let request = RetryDelay {
        failures: 6,
        base_minutes: 10,
    };
    assert_eq!(request.evaluate(), Ok(240));
}

#[test]
fn retry_delay_failures_below_minimum() {
    let request = RetryDelay {
        failures: 0,
        base_minutes: 10,
    };
    assert_eq!(
        request.evaluate(),
        Err(RetryDelayError::FailuresOutsideRange)
    );
}

#[test]
fn retry_delay_failures_above_maximum() {
    let request = RetryDelay {
        failures: 7,
        base_minutes: 10,
    };
    assert_eq!(
        request.evaluate(),
        Err(RetryDelayError::FailuresOutsideRange)
    );
}

#[test]
fn retry_delay_base_minutes_lower_limit() {
    let request = RetryDelay {
        failures: 3,
        base_minutes: 5,
    };
    assert_eq!(request.evaluate(), Ok(20));
}

#[test]
fn retry_delay_base_minutes_upper_limit() {
    let request = RetryDelay {
        failures: 3,
        base_minutes: 60,
    };
    assert_eq!(request.evaluate(), Ok(240));
}

#[test]
fn retry_delay_base_minutes_below_minimum() {
    let request = RetryDelay {
        failures: 3,
        base_minutes: 4,
    };
    assert_eq!(
        request.evaluate(),
        Err(RetryDelayError::BaseMinutesOutsideRange)
    );
}

#[test]
fn retry_delay_base_minutes_above_maximum() {
    let request = RetryDelay {
        failures: 3,
        base_minutes: 61,
    };
    assert_eq!(
        request.evaluate(),
        Err(RetryDelayError::BaseMinutesOutsideRange)
    );
}

#[test]
fn proof_expiry_worked_example() {
    let request = ProofExpiry {
        signed_day: 22,
        archive_days: 30,
    };
    assert_eq!(request.evaluate(), Ok(52));
}

#[test]
fn proof_expiry_signed_day_lower_limit() {
    let request = ProofExpiry {
        signed_day: 0,
        archive_days: 30,
    };
    assert_eq!(request.evaluate(), Ok(30));
}

#[test]
fn proof_expiry_signed_day_upper_limit() {
    let request = ProofExpiry {
        signed_day: 3660,
        archive_days: 30,
    };
    assert_eq!(request.evaluate(), Ok(3690));
}

#[test]
fn proof_expiry_signed_day_below_minimum() {
    let request = ProofExpiry {
        signed_day: -1,
        archive_days: 30,
    };
    assert_eq!(
        request.evaluate(),
        Err(ProofExpiryError::SignedDayOutsideRange)
    );
}

#[test]
fn proof_expiry_signed_day_above_maximum() {
    let request = ProofExpiry {
        signed_day: 3661,
        archive_days: 30,
    };
    assert_eq!(
        request.evaluate(),
        Err(ProofExpiryError::SignedDayOutsideRange)
    );
}

#[test]
fn proof_expiry_archive_days_lower_limit() {
    let request = ProofExpiry {
        signed_day: 22,
        archive_days: 7,
    };
    assert_eq!(request.evaluate(), Ok(29));
}

#[test]
fn proof_expiry_archive_days_upper_limit() {
    let request = ProofExpiry {
        signed_day: 22,
        archive_days: 180,
    };
    assert_eq!(request.evaluate(), Ok(202));
}

#[test]
fn proof_expiry_archive_days_below_minimum() {
    let request = ProofExpiry {
        signed_day: 22,
        archive_days: 6,
    };
    assert_eq!(
        request.evaluate(),
        Err(ProofExpiryError::ArchiveDaysOutsideRange)
    );
}

#[test]
fn proof_expiry_archive_days_above_maximum() {
    let request = ProofExpiry {
        signed_day: 22,
        archive_days: 181,
    };
    assert_eq!(
        request.evaluate(),
        Err(ProofExpiryError::ArchiveDaysOutsideRange)
    );
}

#[test]
fn walk_distance_worked_example() {
    let request = WalkDistance {
        outward_m: 100,
        detour_m: 25,
    };
    assert_eq!(request.evaluate(), Ok(225));
}

#[test]
fn walk_distance_outward_m_lower_limit() {
    let request = WalkDistance {
        outward_m: 0,
        detour_m: 25,
    };
    assert_eq!(request.evaluate(), Ok(25));
}

#[test]
fn walk_distance_outward_m_upper_limit() {
    let request = WalkDistance {
        outward_m: 3000,
        detour_m: 25,
    };
    assert_eq!(request.evaluate(), Ok(6025));
}

#[test]
fn walk_distance_outward_m_below_minimum() {
    let request = WalkDistance {
        outward_m: -1,
        detour_m: 25,
    };
    assert_eq!(
        request.evaluate(),
        Err(WalkDistanceError::OutwardMOutsideRange)
    );
}

#[test]
fn walk_distance_outward_m_above_maximum() {
    let request = WalkDistance {
        outward_m: 3001,
        detour_m: 25,
    };
    assert_eq!(
        request.evaluate(),
        Err(WalkDistanceError::OutwardMOutsideRange)
    );
}

#[test]
fn walk_distance_detour_m_lower_limit() {
    let request = WalkDistance {
        outward_m: 100,
        detour_m: 0,
    };
    assert_eq!(request.evaluate(), Ok(200));
}

#[test]
fn walk_distance_detour_m_upper_limit() {
    let request = WalkDistance {
        outward_m: 100,
        detour_m: 1000,
    };
    assert_eq!(request.evaluate(), Ok(1200));
}

#[test]
fn walk_distance_detour_m_below_minimum() {
    let request = WalkDistance {
        outward_m: 100,
        detour_m: -1,
    };
    assert_eq!(
        request.evaluate(),
        Err(WalkDistanceError::DetourMOutsideRange)
    );
}

#[test]
fn walk_distance_detour_m_above_maximum() {
    let request = WalkDistance {
        outward_m: 100,
        detour_m: 1001,
    };
    assert_eq!(
        request.evaluate(),
        Err(WalkDistanceError::DetourMOutsideRange)
    );
}
