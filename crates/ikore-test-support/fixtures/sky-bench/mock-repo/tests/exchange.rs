use parcel_clearinghouse::exchange::{publish, Command, Fault};
use std::collections::BTreeMap;
#[test]
fn terminal_accepts_reservation_expiry_and_names_the_missing_operand() {
    let message = "sample: intake/reservation_expiry opened_minute=600 hold_minutes=20";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(620));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("hold_minutes"))
    );
}

#[test]
fn terminal_accepts_label_rolls_and_names_the_missing_operand() {
    let message = "sample: intake/label_rolls shipments=85 labels_per_roll=40 spare_labels=4";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(3));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("spare_labels"))
    );
}

#[test]
fn terminal_accepts_counter_staff_and_names_the_missing_operand() {
    let message = "sample: intake/counter_staff walk_ins=45 appointments=20";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(4));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("appointments"))
    );
}

#[test]
fn terminal_accepts_open_places_and_names_the_missing_operand() {
    let message = "sample: intake/open_places bay_quota=50 booked=32 reserved=4";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(14));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("reserved"))
    );
}

#[test]
fn terminal_accepts_receipt_sequence_and_names_the_missing_operand() {
    let message = "sample: intake/receipt_sequence business_day=3 ticket_index=21";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(30021));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("ticket_index"))
    );
}

#[test]
fn terminal_accepts_net_mass_and_names_the_missing_operand() {
    let message = "sample: weighing/net_mass gross_grams=1300 tare_grams=200";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(1100));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("tare_grams"))
    );
}

#[test]
fn terminal_accepts_dimensional_mass_and_names_the_missing_operand() {
    let message = "sample: weighing/dimensional_mass length_cm=50 width_cm=30 height_cm=20";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(6000));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("height_cm"))
    );
}

#[test]
fn terminal_accepts_scale_ticks_and_names_the_missing_operand() {
    let message = "sample: weighing/scale_ticks raw_grams=137 resolution=10";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(14));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("resolution"))
    );
}

#[test]
fn terminal_accepts_drift_band_and_names_the_missing_operand() {
    let message = "sample: weighing/drift_band last_check=980 current_check=1000";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(20));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("current_check"))
    );
}

#[test]
fn terminal_accepts_sample_quorum_and_names_the_missing_operand() {
    let message = "sample: weighing/sample_quorum requested=11 missing=3";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(6));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("missing"))
    );
}

#[test]
fn terminal_accepts_belt_distance_and_names_the_missing_operand() {
    let message = "sample: sorting/belt_distance motor_ticks=800 ticks_per_cm=16";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(50));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("ticks_per_cm"))
    );
}

#[test]
fn terminal_accepts_chute_index_and_names_the_missing_operand() {
    let message = "sample: sorting/chute_index aisle=3 side=1 level=2";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(22));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("level"))
    );
}

#[test]
fn terminal_accepts_sweep_count_and_names_the_missing_operand() {
    let message = "sample: sorting/sweep_count pending_bins=17 arms_online=4";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(5));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("arms_online"))
    );
}

#[test]
fn terminal_accepts_jam_limit_and_names_the_missing_operand() {
    let message = "sample: sorting/jam_limit belt_speed=20 spacing_cm=85";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(5));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("spacing_cm"))
    );
}

#[test]
fn terminal_accepts_reject_share_and_names_the_missing_operand() {
    let message = "sample: sorting/reject_share diverted=15 inspected=200";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(75));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("inspected"))
    );
}

#[test]
fn terminal_accepts_insert_length_and_names_the_missing_operand() {
    let message = "sample: packing/insert_length inside_mm=400 cushion_mm=25";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(350));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("cushion_mm"))
    );
}

#[test]
fn terminal_accepts_tape_budget_and_names_the_missing_operand() {
    let message = "sample: packing/tape_budget seam_mm=200 overlap_mm=20 strips=2";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(480));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("strips"))
    );
}

#[test]
fn terminal_accepts_sheet_count_and_names_the_missing_operand() {
    let message = "sample: packing/sheet_count surface_cm2=2100 sheet_cm2=400";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(6));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("sheet_cm2"))
    );
}

#[test]
fn terminal_accepts_stack_height_and_names_the_missing_operand() {
    let message = "sample: packing/stack_height layers=3 item_mm=80 divider_mm=5";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(250));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("divider_mm"))
    );
}

#[test]
fn terminal_accepts_void_volume_and_names_the_missing_operand() {
    let message = "sample: packing/void_volume box_litres=60 item_litres=34";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(26));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("item_litres"))
    );
}

#[test]
fn terminal_accepts_gate_closes_and_names_the_missing_operand() {
    let message = "sample: dispatch/gate_closes departure_minute=700 safety_minutes=12";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(688));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("safety_minutes"))
    );
}

#[test]
fn terminal_accepts_trailer_loads_and_names_the_missing_operand() {
    let message = "sample: dispatch/trailer_loads pallets=87 trailer_slots=32";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(3));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("trailer_slots"))
    );
}

#[test]
fn terminal_accepts_axle_margin_and_names_the_missing_operand() {
    let message = "sample: dispatch/axle_margin limit_kg=9500 gross_kg=7800";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(1700));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("gross_kg"))
    );
}

#[test]
fn terminal_accepts_dock_rotation_and_names_the_missing_operand() {
    let message = "sample: dispatch/dock_rotation previous_dock=10 closures=2";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(1));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("closures"))
    );
}

#[test]
fn terminal_accepts_linehaul_minutes_and_names_the_missing_operand() {
    let message = "sample: dispatch/linehaul_minutes route_km=150 cruise_kph=60 break_minutes=15";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(165));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("break_minutes"))
    );
}

#[test]
fn terminal_accepts_epoch_bucket_and_names_the_missing_operand() {
    let message = "sample: tracking/epoch_bucket unix_seconds=122 width_seconds=60";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(2));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("width_seconds"))
    );
}

#[test]
fn terminal_accepts_gap_seconds_and_names_the_missing_operand() {
    let message = "sample: tracking/gap_seconds new_tick=340 old_tick=345";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(0));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("old_tick"))
    );
}

#[test]
fn terminal_accepts_watermark_and_names_the_missing_operand() {
    let message = "sample: tracking/watermark newest_minute=90 lateness=15";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(75));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("lateness"))
    );
}

#[test]
fn terminal_accepts_sequence_page_and_names_the_missing_operand() {
    let message = "sample: tracking/sequence_page ordinal=65 page_size=32";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(2));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("page_size"))
    );
}

#[test]
fn terminal_accepts_retention_slots_and_names_the_missing_operand() {
    let message = "sample: tracking/retention_slots days_kept=7 samples_daily=96";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(672));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("samples_daily"))
    );
}

#[test]
fn terminal_accepts_assess_duty_and_names_the_missing_operand() {
    let message =
        "sample: customs/assess_duty declared_cents=15000 exemption_cents=5000 basis_points=750";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(750));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("basis_points"))
    );
}

#[test]
fn terminal_accepts_form_pages_and_names_the_missing_operand() {
    let message = "sample: customs/form_pages line_items=25 annex_size=10";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(4));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("annex_size"))
    );
}

#[test]
fn terminal_accepts_bond_margin_and_names_the_missing_operand() {
    let message = "sample: customs/bond_margin guarantee=10000 assessed=9000";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(1000));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("assessed"))
    );
}

#[test]
fn terminal_accepts_sample_stride_and_names_the_missing_operand() {
    let message = "sample: customs/sample_stride entries=203 inspections=20";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(10));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("inspections"))
    );
}

#[test]
fn terminal_accepts_hold_deadline_and_names_the_missing_operand() {
    let message = "sample: customs/hold_deadline filed_hour=100 review_days=3";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(172));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("review_days"))
    );
}

#[test]
fn terminal_accepts_arrival_window_and_names_the_missing_operand() {
    let message =
        "sample: delivery/arrival_window slot_start=600 grace_minutes=15 travel_minutes=30";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(645));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("travel_minutes"))
    );
}

#[test]
fn terminal_accepts_locker_pin_and_names_the_missing_operand() {
    let message = "sample: delivery/locker_pin route_id=11 stop_id=7 salt=9";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(577));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("salt"))
    );
}

#[test]
fn terminal_accepts_retry_delay_and_names_the_missing_operand() {
    let message = "sample: delivery/retry_delay failures=3 base_minutes=10";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(40));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("base_minutes"))
    );
}

#[test]
fn terminal_accepts_proof_expiry_and_names_the_missing_operand() {
    let message = "sample: delivery/proof_expiry signed_day=22 archive_days=30";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(52));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("archive_days"))
    );
}

#[test]
fn terminal_accepts_walk_distance_and_names_the_missing_operand() {
    let message = "sample: delivery/walk_distance outward_m=100 detour_m=25";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(225));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("detour_m"))
    );
}

#[test]
fn terminal_accepts_refund_window_and_names_the_missing_operand() {
    let message = "sample: returns/refund_window sale_day=40 grace_days=14";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(54));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("grace_days"))
    );
}

#[test]
fn terminal_accepts_restock_fee_and_names_the_missing_operand() {
    let message = "sample: returns/restock_fee paid_cents=2399 fee_percent=12";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(287));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("fee_percent"))
    );
}

#[test]
fn terminal_accepts_usable_stock_and_names_the_missing_operand() {
    let message = "sample: returns/usable_stock received_units=50 damaged_units=7 reserved_units=4";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(39));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("reserved_units"))
    );
}

#[test]
fn terminal_accepts_pickup_cycles_and_names_the_missing_operand() {
    let message = "sample: returns/pickup_cycles reverse_bags=29 capacity_bags=7";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(5));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("capacity_bags"))
    );
}

#[test]
fn terminal_accepts_credit_ceiling_and_names_the_missing_operand() {
    let message = "sample: returns/credit_ceiling paid_amount=2000 prior_credit=450 deduction=150";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(1400));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("deduction"))
    );
}

#[test]
fn terminal_accepts_insured_award_and_names_the_missing_operand() {
    let message =
        "sample: claims/insured_award evidence_cents=60000 deductible=1200 policy_cap=50000";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(50000));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("policy_cap"))
    );
}

#[test]
fn terminal_accepts_evidence_deadline_and_names_the_missing_operand() {
    let message = "sample: claims/evidence_deadline incident_hour=42 notice_hours=24";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(66));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("notice_hours"))
    );
}

#[test]
fn terminal_accepts_salvage_credit_and_names_the_missing_operand() {
    let message = "sample: claims/salvage_credit gross_award=8000 recovered_value=300";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(7700));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("recovered_value"))
    );
}

#[test]
fn terminal_accepts_photo_quota_and_names_the_missing_operand() {
    let message = "sample: claims/photo_quota faces=6 extra_angles=4";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(16));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("extra_angles"))
    );
}

#[test]
fn terminal_accepts_review_priority_and_names_the_missing_operand() {
    let message = "sample: claims/review_priority severity=3 age_days=9 disputed=1";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(139));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("disputed"))
    );
}

#[test]
fn terminal_accepts_billable_units_and_names_the_missing_operand() {
    let message = "sample: billing/billable_units mass_grams=1025 unit_grams=500";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(3));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("unit_grams"))
    );
}

#[test]
fn terminal_accepts_fuel_charge_and_names_the_missing_operand() {
    let message = "sample: billing/fuel_charge freight_cents=10000 levy_bp=125";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(125));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("levy_bp"))
    );
}

#[test]
fn terminal_accepts_tax_base_and_names_the_missing_operand() {
    let message = "sample: billing/tax_base line_cents=9000 allowance=2500 fee_cents=80";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(6580));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("fee_cents"))
    );
}

#[test]
fn terminal_accepts_invoice_due_and_names_the_missing_operand() {
    let message = "sample: billing/invoice_due posted_day=20 term_days=45";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(65));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("term_days"))
    );
}

#[test]
fn terminal_accepts_arrears_and_names_the_missing_operand() {
    let message = "sample: billing/arrears due_cents=6900 paid_cents=2500";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(4400));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("paid_cents"))
    );
}

#[test]
fn terminal_accepts_payout_amount_and_names_the_missing_operand() {
    let message = "sample: remittance/payout_amount cleared_cents=10000 holdback_bp=250";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(9750));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("holdback_bp"))
    );
}

#[test]
fn terminal_accepts_bank_cutoff_and_names_the_missing_operand() {
    let message = "sample: remittance/bank_cutoff utc_minute=1380 offset_minutes=120";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(60));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("offset_minutes"))
    );
}

#[test]
fn terminal_accepts_wire_bundles_and_names_the_missing_operand() {
    let message = "sample: remittance/wire_bundles transfers=501 per_file=100";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(6));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("per_file"))
    );
}

#[test]
fn terminal_accepts_reserve_delta_and_names_the_missing_operand() {
    let message = "sample: remittance/reserve_delta target_reserve=7000 held_cents=7200";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(-200));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("held_cents"))
    );
}

#[test]
fn terminal_accepts_reconcile_net_and_names_the_missing_operand() {
    let message = "sample: remittance/reconcile_net credits=98000 reversals=2500 bank_fee=120";
    let complete = Command::parse(message).unwrap();
    assert_eq!(complete.execute(&BTreeMap::new()), Ok(95380));
    let (short, _) = message.rsplit_once(' ').unwrap();
    let incomplete = Command::parse(short).unwrap();
    assert_eq!(
        incomplete.execute(&BTreeMap::new()),
        Err(Fault::MissingOperand("bank_fee"))
    );
}

#[test]
fn dependent_request_can_precede_its_source() {
    let script="units: billing/billable_units mass_grams=$physical unit_grams=500\nphysical: weighing/net_mass gross_grams=1400 tare_grams=350";
    let results = publish(script, &BTreeMap::new()).unwrap();
    assert_eq!(results["physical"], 1050);
    assert_eq!(results["units"], 3);
}

#[test]
fn failed_publication_never_leaks_a_partial_result() {
    let prior = BTreeMap::from([("yesterday".into(), 45)]);
    let script="good: tracking/epoch_bucket unix_seconds=$yesterday width_seconds=5\nbad: tracking/epoch_bucket unix_seconds=$good width_seconds=0";
    assert!(matches!(
        publish(script, &prior),
        Err(Fault::OutOfRange {
            field: "width_seconds",
            ..
        })
    ));
    assert_eq!(prior.len(), 1);
}

#[test]
fn unresolved_dependencies_distinguish_a_cycle_from_an_unknown_binding() {
    let circular="a: weighing/net_mass gross_grams=$b tare_grams=0\nb: weighing/net_mass gross_grams=$a tare_grams=0";
    let empty = BTreeMap::new();
    assert_eq!(
        publish(circular, &empty),
        Err(Fault::CyclicBindings(vec!["a".into(), "b".into()]))
    );
    assert_eq!(
        publish(circular.lines().next().unwrap(), &empty),
        Err(Fault::UnknownBinding("b".into()))
    );
}
