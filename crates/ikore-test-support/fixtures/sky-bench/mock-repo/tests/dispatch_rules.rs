use parcel_clearinghouse::dispatch::*;
#[test]
fn gate_closes_worked_example() {
    let request = GateCloses {
        departure_minute: 700,
        safety_minutes: 12,
    };
    assert_eq!(request.evaluate(), Ok(688));
}

#[test]
fn gate_closes_departure_minute_lower_limit() {
    let request = GateCloses {
        departure_minute: 20,
        safety_minutes: 12,
    };
    assert_eq!(request.evaluate(), Ok(8));
}

#[test]
fn gate_closes_departure_minute_upper_limit() {
    let request = GateCloses {
        departure_minute: 2880,
        safety_minutes: 12,
    };
    assert_eq!(request.evaluate(), Ok(2868));
}

#[test]
fn gate_closes_departure_minute_below_minimum() {
    let request = GateCloses {
        departure_minute: 19,
        safety_minutes: 12,
    };
    assert_eq!(
        request.evaluate(),
        Err(GateClosesError::DepartureMinuteOutsideRange)
    );
}

#[test]
fn gate_closes_departure_minute_above_maximum() {
    let request = GateCloses {
        departure_minute: 2881,
        safety_minutes: 12,
    };
    assert_eq!(
        request.evaluate(),
        Err(GateClosesError::DepartureMinuteOutsideRange)
    );
}

#[test]
fn gate_closes_safety_minutes_lower_limit() {
    let request = GateCloses {
        departure_minute: 700,
        safety_minutes: 1,
    };
    assert_eq!(request.evaluate(), Ok(699));
}

#[test]
fn gate_closes_safety_minutes_upper_limit() {
    let request = GateCloses {
        departure_minute: 700,
        safety_minutes: 20,
    };
    assert_eq!(request.evaluate(), Ok(680));
}

#[test]
fn gate_closes_safety_minutes_below_minimum() {
    let request = GateCloses {
        departure_minute: 700,
        safety_minutes: 0,
    };
    assert_eq!(
        request.evaluate(),
        Err(GateClosesError::SafetyMinutesOutsideRange)
    );
}

#[test]
fn gate_closes_safety_minutes_above_maximum() {
    let request = GateCloses {
        departure_minute: 700,
        safety_minutes: 21,
    };
    assert_eq!(
        request.evaluate(),
        Err(GateClosesError::SafetyMinutesOutsideRange)
    );
}

#[test]
fn trailer_loads_worked_example() {
    let request = TrailerLoads {
        pallets: 87,
        trailer_slots: 32,
    };
    assert_eq!(request.evaluate(), Ok(3));
}

#[test]
fn trailer_loads_pallets_lower_limit() {
    let request = TrailerLoads {
        pallets: 0,
        trailer_slots: 32,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn trailer_loads_pallets_upper_limit() {
    let request = TrailerLoads {
        pallets: 480,
        trailer_slots: 32,
    };
    assert_eq!(request.evaluate(), Ok(15));
}

#[test]
fn trailer_loads_pallets_below_minimum() {
    let request = TrailerLoads {
        pallets: -1,
        trailer_slots: 32,
    };
    assert_eq!(
        request.evaluate(),
        Err(TrailerLoadsError::PalletsOutsideRange)
    );
}

#[test]
fn trailer_loads_pallets_above_maximum() {
    let request = TrailerLoads {
        pallets: 481,
        trailer_slots: 32,
    };
    assert_eq!(
        request.evaluate(),
        Err(TrailerLoadsError::PalletsOutsideRange)
    );
}

#[test]
fn trailer_loads_trailer_slots_lower_limit() {
    let request = TrailerLoads {
        pallets: 87,
        trailer_slots: 1,
    };
    assert_eq!(request.evaluate(), Ok(87));
}

#[test]
fn trailer_loads_trailer_slots_upper_limit() {
    let request = TrailerLoads {
        pallets: 87,
        trailer_slots: 48,
    };
    assert_eq!(request.evaluate(), Ok(2));
}

#[test]
fn trailer_loads_trailer_slots_below_minimum() {
    let request = TrailerLoads {
        pallets: 87,
        trailer_slots: 0,
    };
    assert_eq!(
        request.evaluate(),
        Err(TrailerLoadsError::TrailerSlotsOutsideRange)
    );
}

#[test]
fn trailer_loads_trailer_slots_above_maximum() {
    let request = TrailerLoads {
        pallets: 87,
        trailer_slots: 49,
    };
    assert_eq!(
        request.evaluate(),
        Err(TrailerLoadsError::TrailerSlotsOutsideRange)
    );
}

#[test]
fn axle_margin_worked_example() {
    let request = AxleMargin {
        limit_kg: 9500,
        gross_kg: 7800,
    };
    assert_eq!(request.evaluate(), Ok(1700));
}

#[test]
fn axle_margin_limit_kg_lower_limit() {
    let request = AxleMargin {
        limit_kg: 1000,
        gross_kg: 7800,
    };
    assert_eq!(request.evaluate(), Ok(-6800));
}

#[test]
fn axle_margin_limit_kg_upper_limit() {
    let request = AxleMargin {
        limit_kg: 24000,
        gross_kg: 7800,
    };
    assert_eq!(request.evaluate(), Ok(16200));
}

#[test]
fn axle_margin_limit_kg_below_minimum() {
    let request = AxleMargin {
        limit_kg: 999,
        gross_kg: 7800,
    };
    assert_eq!(
        request.evaluate(),
        Err(AxleMarginError::LimitKgOutsideRange)
    );
}

#[test]
fn axle_margin_limit_kg_above_maximum() {
    let request = AxleMargin {
        limit_kg: 24001,
        gross_kg: 7800,
    };
    assert_eq!(
        request.evaluate(),
        Err(AxleMarginError::LimitKgOutsideRange)
    );
}

#[test]
fn axle_margin_gross_kg_lower_limit() {
    let request = AxleMargin {
        limit_kg: 9500,
        gross_kg: 0,
    };
    assert_eq!(request.evaluate(), Ok(9500));
}

#[test]
fn axle_margin_gross_kg_upper_limit() {
    let request = AxleMargin {
        limit_kg: 9500,
        gross_kg: 30000,
    };
    assert_eq!(request.evaluate(), Ok(-20500));
}

#[test]
fn axle_margin_gross_kg_below_minimum() {
    let request = AxleMargin {
        limit_kg: 9500,
        gross_kg: -1,
    };
    assert_eq!(
        request.evaluate(),
        Err(AxleMarginError::GrossKgOutsideRange)
    );
}

#[test]
fn axle_margin_gross_kg_above_maximum() {
    let request = AxleMargin {
        limit_kg: 9500,
        gross_kg: 30001,
    };
    assert_eq!(
        request.evaluate(),
        Err(AxleMarginError::GrossKgOutsideRange)
    );
}

#[test]
fn dock_rotation_worked_example() {
    let request = DockRotation {
        previous_dock: 10,
        closures: 2,
    };
    assert_eq!(request.evaluate(), Ok(1));
}

#[test]
fn dock_rotation_previous_dock_lower_limit() {
    let request = DockRotation {
        previous_dock: 0,
        closures: 2,
    };
    assert_eq!(request.evaluate(), Ok(3));
}

#[test]
fn dock_rotation_previous_dock_upper_limit() {
    let request = DockRotation {
        previous_dock: 11,
        closures: 2,
    };
    assert_eq!(request.evaluate(), Ok(2));
}

#[test]
fn dock_rotation_previous_dock_below_minimum() {
    let request = DockRotation {
        previous_dock: -1,
        closures: 2,
    };
    assert_eq!(
        request.evaluate(),
        Err(DockRotationError::PreviousDockOutsideRange)
    );
}

#[test]
fn dock_rotation_previous_dock_above_maximum() {
    let request = DockRotation {
        previous_dock: 12,
        closures: 2,
    };
    assert_eq!(
        request.evaluate(),
        Err(DockRotationError::PreviousDockOutsideRange)
    );
}

#[test]
fn dock_rotation_closures_lower_limit() {
    let request = DockRotation {
        previous_dock: 10,
        closures: 0,
    };
    assert_eq!(request.evaluate(), Ok(11));
}

#[test]
fn dock_rotation_closures_upper_limit() {
    let request = DockRotation {
        previous_dock: 10,
        closures: 10,
    };
    assert_eq!(request.evaluate(), Ok(9));
}

#[test]
fn dock_rotation_closures_below_minimum() {
    let request = DockRotation {
        previous_dock: 10,
        closures: -1,
    };
    assert_eq!(
        request.evaluate(),
        Err(DockRotationError::ClosuresOutsideRange)
    );
}

#[test]
fn dock_rotation_closures_above_maximum() {
    let request = DockRotation {
        previous_dock: 10,
        closures: 11,
    };
    assert_eq!(
        request.evaluate(),
        Err(DockRotationError::ClosuresOutsideRange)
    );
}

#[test]
fn linehaul_minutes_worked_example() {
    let request = LinehaulMinutes {
        route_km: 150,
        cruise_kph: 60,
        break_minutes: 15,
    };
    assert_eq!(request.evaluate(), Ok(165));
}

#[test]
fn linehaul_minutes_route_km_lower_limit() {
    let request = LinehaulMinutes {
        route_km: 1,
        cruise_kph: 60,
        break_minutes: 15,
    };
    assert_eq!(request.evaluate(), Ok(16));
}

#[test]
fn linehaul_minutes_route_km_upper_limit() {
    let request = LinehaulMinutes {
        route_km: 2500,
        cruise_kph: 60,
        break_minutes: 15,
    };
    assert_eq!(request.evaluate(), Ok(2515));
}

#[test]
fn linehaul_minutes_route_km_below_minimum() {
    let request = LinehaulMinutes {
        route_km: 0,
        cruise_kph: 60,
        break_minutes: 15,
    };
    assert_eq!(
        request.evaluate(),
        Err(LinehaulMinutesError::RouteKmOutsideRange)
    );
}

#[test]
fn linehaul_minutes_route_km_above_maximum() {
    let request = LinehaulMinutes {
        route_km: 2501,
        cruise_kph: 60,
        break_minutes: 15,
    };
    assert_eq!(
        request.evaluate(),
        Err(LinehaulMinutesError::RouteKmOutsideRange)
    );
}

#[test]
fn linehaul_minutes_cruise_kph_lower_limit() {
    let request = LinehaulMinutes {
        route_km: 150,
        cruise_kph: 15,
        break_minutes: 15,
    };
    assert_eq!(request.evaluate(), Ok(615));
}

#[test]
fn linehaul_minutes_cruise_kph_upper_limit() {
    let request = LinehaulMinutes {
        route_km: 150,
        cruise_kph: 100,
        break_minutes: 15,
    };
    assert_eq!(request.evaluate(), Ok(105));
}

#[test]
fn linehaul_minutes_cruise_kph_below_minimum() {
    let request = LinehaulMinutes {
        route_km: 150,
        cruise_kph: 14,
        break_minutes: 15,
    };
    assert_eq!(
        request.evaluate(),
        Err(LinehaulMinutesError::CruiseKphOutsideRange)
    );
}

#[test]
fn linehaul_minutes_cruise_kph_above_maximum() {
    let request = LinehaulMinutes {
        route_km: 150,
        cruise_kph: 101,
        break_minutes: 15,
    };
    assert_eq!(
        request.evaluate(),
        Err(LinehaulMinutesError::CruiseKphOutsideRange)
    );
}

#[test]
fn linehaul_minutes_break_minutes_lower_limit() {
    let request = LinehaulMinutes {
        route_km: 150,
        cruise_kph: 60,
        break_minutes: 0,
    };
    assert_eq!(request.evaluate(), Ok(150));
}

#[test]
fn linehaul_minutes_break_minutes_upper_limit() {
    let request = LinehaulMinutes {
        route_km: 150,
        cruise_kph: 60,
        break_minutes: 180,
    };
    assert_eq!(request.evaluate(), Ok(330));
}

#[test]
fn linehaul_minutes_break_minutes_below_minimum() {
    let request = LinehaulMinutes {
        route_km: 150,
        cruise_kph: 60,
        break_minutes: -1,
    };
    assert_eq!(
        request.evaluate(),
        Err(LinehaulMinutesError::BreakMinutesOutsideRange)
    );
}

#[test]
fn linehaul_minutes_break_minutes_above_maximum() {
    let request = LinehaulMinutes {
        route_km: 150,
        cruise_kph: 60,
        break_minutes: 181,
    };
    assert_eq!(
        request.evaluate(),
        Err(LinehaulMinutesError::BreakMinutesOutsideRange)
    );
}
