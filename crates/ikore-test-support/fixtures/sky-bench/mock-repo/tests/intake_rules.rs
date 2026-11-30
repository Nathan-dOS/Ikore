use parcel_clearinghouse::intake::*;
#[test]
fn reservation_expiry_worked_example() {
    let request = ReservationExpiry {
        opened_minute: 600,
        hold_minutes: 20,
    };
    assert_eq!(request.evaluate(), Ok(620));
}

#[test]
fn reservation_expiry_opened_minute_lower_limit() {
    let request = ReservationExpiry {
        opened_minute: 0,
        hold_minutes: 20,
    };
    assert_eq!(request.evaluate(), Ok(20));
}

#[test]
fn reservation_expiry_opened_minute_upper_limit() {
    let request = ReservationExpiry {
        opened_minute: 525600,
        hold_minutes: 20,
    };
    assert_eq!(request.evaluate(), Ok(525620));
}

#[test]
fn reservation_expiry_opened_minute_below_minimum() {
    let request = ReservationExpiry {
        opened_minute: -1,
        hold_minutes: 20,
    };
    assert_eq!(
        request.evaluate(),
        Err(ReservationExpiryError::OpenedMinuteOutsideRange)
    );
}

#[test]
fn reservation_expiry_opened_minute_above_maximum() {
    let request = ReservationExpiry {
        opened_minute: 525601,
        hold_minutes: 20,
    };
    assert_eq!(
        request.evaluate(),
        Err(ReservationExpiryError::OpenedMinuteOutsideRange)
    );
}

#[test]
fn reservation_expiry_hold_minutes_lower_limit() {
    let request = ReservationExpiry {
        opened_minute: 600,
        hold_minutes: 1,
    };
    assert_eq!(request.evaluate(), Ok(601));
}

#[test]
fn reservation_expiry_hold_minutes_upper_limit() {
    let request = ReservationExpiry {
        opened_minute: 600,
        hold_minutes: 90,
    };
    assert_eq!(request.evaluate(), Ok(690));
}

#[test]
fn reservation_expiry_hold_minutes_below_minimum() {
    let request = ReservationExpiry {
        opened_minute: 600,
        hold_minutes: 0,
    };
    assert_eq!(
        request.evaluate(),
        Err(ReservationExpiryError::HoldMinutesOutsideRange)
    );
}

#[test]
fn reservation_expiry_hold_minutes_above_maximum() {
    let request = ReservationExpiry {
        opened_minute: 600,
        hold_minutes: 91,
    };
    assert_eq!(
        request.evaluate(),
        Err(ReservationExpiryError::HoldMinutesOutsideRange)
    );
}

#[test]
fn label_rolls_worked_example() {
    let request = LabelRolls {
        shipments: 85,
        labels_per_roll: 40,
        spare_labels: 4,
    };
    assert_eq!(request.evaluate(), Ok(3));
}

#[test]
fn label_rolls_shipments_lower_limit() {
    let request = LabelRolls {
        shipments: 1,
        labels_per_roll: 40,
        spare_labels: 4,
    };
    assert_eq!(request.evaluate(), Ok(1));
}

#[test]
fn label_rolls_shipments_upper_limit() {
    let request = LabelRolls {
        shipments: 1200,
        labels_per_roll: 40,
        spare_labels: 4,
    };
    assert_eq!(request.evaluate(), Ok(31));
}

#[test]
fn label_rolls_shipments_below_minimum() {
    let request = LabelRolls {
        shipments: 0,
        labels_per_roll: 40,
        spare_labels: 4,
    };
    assert_eq!(
        request.evaluate(),
        Err(LabelRollsError::ShipmentsOutsideRange)
    );
}

#[test]
fn label_rolls_shipments_above_maximum() {
    let request = LabelRolls {
        shipments: 1201,
        labels_per_roll: 40,
        spare_labels: 4,
    };
    assert_eq!(
        request.evaluate(),
        Err(LabelRollsError::ShipmentsOutsideRange)
    );
}

#[test]
fn label_rolls_labels_per_roll_lower_limit() {
    let request = LabelRolls {
        shipments: 85,
        labels_per_roll: 40,
        spare_labels: 4,
    };
    assert_eq!(request.evaluate(), Ok(3));
}

#[test]
fn label_rolls_labels_per_roll_upper_limit() {
    let request = LabelRolls {
        shipments: 85,
        labels_per_roll: 160,
        spare_labels: 4,
    };
    assert_eq!(request.evaluate(), Ok(1));
}

#[test]
fn label_rolls_labels_per_roll_below_minimum() {
    let request = LabelRolls {
        shipments: 85,
        labels_per_roll: 39,
        spare_labels: 4,
    };
    assert_eq!(
        request.evaluate(),
        Err(LabelRollsError::LabelsPerRollOutsideRange)
    );
}

#[test]
fn label_rolls_labels_per_roll_above_maximum() {
    let request = LabelRolls {
        shipments: 85,
        labels_per_roll: 161,
        spare_labels: 4,
    };
    assert_eq!(
        request.evaluate(),
        Err(LabelRollsError::LabelsPerRollOutsideRange)
    );
}

#[test]
fn label_rolls_spare_labels_lower_limit() {
    let request = LabelRolls {
        shipments: 85,
        labels_per_roll: 40,
        spare_labels: 0,
    };
    assert_eq!(request.evaluate(), Ok(3));
}

#[test]
fn label_rolls_spare_labels_upper_limit() {
    let request = LabelRolls {
        shipments: 85,
        labels_per_roll: 40,
        spare_labels: 100,
    };
    assert_eq!(request.evaluate(), Ok(5));
}

#[test]
fn label_rolls_spare_labels_below_minimum() {
    let request = LabelRolls {
        shipments: 85,
        labels_per_roll: 40,
        spare_labels: -1,
    };
    assert_eq!(
        request.evaluate(),
        Err(LabelRollsError::SpareLabelsOutsideRange)
    );
}

#[test]
fn label_rolls_spare_labels_above_maximum() {
    let request = LabelRolls {
        shipments: 85,
        labels_per_roll: 40,
        spare_labels: 101,
    };
    assert_eq!(
        request.evaluate(),
        Err(LabelRollsError::SpareLabelsOutsideRange)
    );
}

#[test]
fn counter_staff_worked_example() {
    let request = CounterStaff {
        walk_ins: 45,
        appointments: 20,
    };
    assert_eq!(request.evaluate(), Ok(4));
}

#[test]
fn counter_staff_walk_ins_lower_limit() {
    let request = CounterStaff {
        walk_ins: 0,
        appointments: 20,
    };
    assert_eq!(request.evaluate(), Ok(2));
}

#[test]
fn counter_staff_walk_ins_upper_limit() {
    let request = CounterStaff {
        walk_ins: 480,
        appointments: 20,
    };
    assert_eq!(request.evaluate(), Ok(22));
}

#[test]
fn counter_staff_walk_ins_below_minimum() {
    let request = CounterStaff {
        walk_ins: -1,
        appointments: 20,
    };
    assert_eq!(
        request.evaluate(),
        Err(CounterStaffError::WalkInsOutsideRange)
    );
}

#[test]
fn counter_staff_walk_ins_above_maximum() {
    let request = CounterStaff {
        walk_ins: 481,
        appointments: 20,
    };
    assert_eq!(
        request.evaluate(),
        Err(CounterStaffError::WalkInsOutsideRange)
    );
}

#[test]
fn counter_staff_appointments_lower_limit() {
    let request = CounterStaff {
        walk_ins: 45,
        appointments: 0,
    };
    assert_eq!(request.evaluate(), Ok(2));
}

#[test]
fn counter_staff_appointments_upper_limit() {
    let request = CounterStaff {
        walk_ins: 45,
        appointments: 240,
    };
    assert_eq!(request.evaluate(), Ok(22));
}

#[test]
fn counter_staff_appointments_below_minimum() {
    let request = CounterStaff {
        walk_ins: 45,
        appointments: -1,
    };
    assert_eq!(
        request.evaluate(),
        Err(CounterStaffError::AppointmentsOutsideRange)
    );
}

#[test]
fn counter_staff_appointments_above_maximum() {
    let request = CounterStaff {
        walk_ins: 45,
        appointments: 241,
    };
    assert_eq!(
        request.evaluate(),
        Err(CounterStaffError::AppointmentsOutsideRange)
    );
}

#[test]
fn open_places_worked_example() {
    let request = OpenPlaces {
        bay_quota: 50,
        booked: 32,
        reserved: 4,
    };
    assert_eq!(request.evaluate(), Ok(14));
}

#[test]
fn open_places_bay_quota_lower_limit() {
    let request = OpenPlaces {
        bay_quota: 1,
        booked: 32,
        reserved: 4,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn open_places_bay_quota_upper_limit() {
    let request = OpenPlaces {
        bay_quota: 120,
        booked: 32,
        reserved: 4,
    };
    assert_eq!(request.evaluate(), Ok(84));
}

#[test]
fn open_places_bay_quota_below_minimum() {
    let request = OpenPlaces {
        bay_quota: 0,
        booked: 32,
        reserved: 4,
    };
    assert_eq!(
        request.evaluate(),
        Err(OpenPlacesError::BayQuotaOutsideRange)
    );
}

#[test]
fn open_places_bay_quota_above_maximum() {
    let request = OpenPlaces {
        bay_quota: 121,
        booked: 32,
        reserved: 4,
    };
    assert_eq!(
        request.evaluate(),
        Err(OpenPlacesError::BayQuotaOutsideRange)
    );
}

#[test]
fn open_places_booked_lower_limit() {
    let request = OpenPlaces {
        bay_quota: 50,
        booked: 0,
        reserved: 4,
    };
    assert_eq!(request.evaluate(), Ok(46));
}

#[test]
fn open_places_booked_upper_limit() {
    let request = OpenPlaces {
        bay_quota: 50,
        booked: 120,
        reserved: 4,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn open_places_booked_below_minimum() {
    let request = OpenPlaces {
        bay_quota: 50,
        booked: -1,
        reserved: 4,
    };
    assert_eq!(request.evaluate(), Err(OpenPlacesError::BookedOutsideRange));
}

#[test]
fn open_places_booked_above_maximum() {
    let request = OpenPlaces {
        bay_quota: 50,
        booked: 121,
        reserved: 4,
    };
    assert_eq!(request.evaluate(), Err(OpenPlacesError::BookedOutsideRange));
}

#[test]
fn open_places_reserved_lower_limit() {
    let request = OpenPlaces {
        bay_quota: 50,
        booked: 32,
        reserved: 0,
    };
    assert_eq!(request.evaluate(), Ok(18));
}

#[test]
fn open_places_reserved_upper_limit() {
    let request = OpenPlaces {
        bay_quota: 50,
        booked: 32,
        reserved: 24,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn open_places_reserved_below_minimum() {
    let request = OpenPlaces {
        bay_quota: 50,
        booked: 32,
        reserved: -1,
    };
    assert_eq!(
        request.evaluate(),
        Err(OpenPlacesError::ReservedOutsideRange)
    );
}

#[test]
fn open_places_reserved_above_maximum() {
    let request = OpenPlaces {
        bay_quota: 50,
        booked: 32,
        reserved: 25,
    };
    assert_eq!(
        request.evaluate(),
        Err(OpenPlacesError::ReservedOutsideRange)
    );
}

#[test]
fn receipt_sequence_worked_example() {
    let request = ReceiptSequence {
        business_day: 3,
        ticket_index: 21,
    };
    assert_eq!(request.evaluate(), Ok(30021));
}

#[test]
fn receipt_sequence_business_day_lower_limit() {
    let request = ReceiptSequence {
        business_day: 1,
        ticket_index: 21,
    };
    assert_eq!(request.evaluate(), Ok(10021));
}

#[test]
fn receipt_sequence_business_day_upper_limit() {
    let request = ReceiptSequence {
        business_day: 366,
        ticket_index: 21,
    };
    assert_eq!(request.evaluate(), Ok(3660021));
}

#[test]
fn receipt_sequence_business_day_below_minimum() {
    let request = ReceiptSequence {
        business_day: 0,
        ticket_index: 21,
    };
    assert_eq!(
        request.evaluate(),
        Err(ReceiptSequenceError::BusinessDayOutsideRange)
    );
}

#[test]
fn receipt_sequence_business_day_above_maximum() {
    let request = ReceiptSequence {
        business_day: 367,
        ticket_index: 21,
    };
    assert_eq!(
        request.evaluate(),
        Err(ReceiptSequenceError::BusinessDayOutsideRange)
    );
}

#[test]
fn receipt_sequence_ticket_index_lower_limit() {
    let request = ReceiptSequence {
        business_day: 3,
        ticket_index: 1,
    };
    assert_eq!(request.evaluate(), Ok(30001));
}

#[test]
fn receipt_sequence_ticket_index_upper_limit() {
    let request = ReceiptSequence {
        business_day: 3,
        ticket_index: 9999,
    };
    assert_eq!(request.evaluate(), Ok(39999));
}

#[test]
fn receipt_sequence_ticket_index_below_minimum() {
    let request = ReceiptSequence {
        business_day: 3,
        ticket_index: 0,
    };
    assert_eq!(
        request.evaluate(),
        Err(ReceiptSequenceError::TicketIndexOutsideRange)
    );
}

#[test]
fn receipt_sequence_ticket_index_above_maximum() {
    let request = ReceiptSequence {
        business_day: 3,
        ticket_index: 10000,
    };
    assert_eq!(
        request.evaluate(),
        Err(ReceiptSequenceError::TicketIndexOutsideRange)
    );
}
