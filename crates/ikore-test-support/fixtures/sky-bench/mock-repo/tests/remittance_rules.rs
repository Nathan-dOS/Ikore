use parcel_clearinghouse::remittance::*;
#[test]
fn payout_amount_worked_example() {
    let request = PayoutAmount {
        cleared_cents: 10000,
        holdback_bp: 250,
    };
    assert_eq!(request.evaluate(), Ok(9750));
}

#[test]
fn payout_amount_cleared_cents_lower_limit() {
    let request = PayoutAmount {
        cleared_cents: 0,
        holdback_bp: 250,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn payout_amount_cleared_cents_upper_limit() {
    let request = PayoutAmount {
        cleared_cents: 900000,
        holdback_bp: 250,
    };
    assert_eq!(request.evaluate(), Ok(877500));
}

#[test]
fn payout_amount_cleared_cents_below_minimum() {
    let request = PayoutAmount {
        cleared_cents: -1,
        holdback_bp: 250,
    };
    assert_eq!(
        request.evaluate(),
        Err(PayoutAmountError::ClearedCentsOutsideRange)
    );
}

#[test]
fn payout_amount_cleared_cents_above_maximum() {
    let request = PayoutAmount {
        cleared_cents: 900001,
        holdback_bp: 250,
    };
    assert_eq!(
        request.evaluate(),
        Err(PayoutAmountError::ClearedCentsOutsideRange)
    );
}

#[test]
fn payout_amount_holdback_bp_lower_limit() {
    let request = PayoutAmount {
        cleared_cents: 10000,
        holdback_bp: 0,
    };
    assert_eq!(request.evaluate(), Ok(10000));
}

#[test]
fn payout_amount_holdback_bp_upper_limit() {
    let request = PayoutAmount {
        cleared_cents: 10000,
        holdback_bp: 3000,
    };
    assert_eq!(request.evaluate(), Ok(7000));
}

#[test]
fn payout_amount_holdback_bp_below_minimum() {
    let request = PayoutAmount {
        cleared_cents: 10000,
        holdback_bp: -1,
    };
    assert_eq!(
        request.evaluate(),
        Err(PayoutAmountError::HoldbackBpOutsideRange)
    );
}

#[test]
fn payout_amount_holdback_bp_above_maximum() {
    let request = PayoutAmount {
        cleared_cents: 10000,
        holdback_bp: 3001,
    };
    assert_eq!(
        request.evaluate(),
        Err(PayoutAmountError::HoldbackBpOutsideRange)
    );
}

#[test]
fn bank_cutoff_worked_example() {
    let request = BankCutoff {
        utc_minute: 1380,
        offset_minutes: 120,
    };
    assert_eq!(request.evaluate(), Ok(60));
}

#[test]
fn bank_cutoff_utc_minute_lower_limit() {
    let request = BankCutoff {
        utc_minute: 0,
        offset_minutes: 120,
    };
    assert_eq!(request.evaluate(), Ok(120));
}

#[test]
fn bank_cutoff_utc_minute_upper_limit() {
    let request = BankCutoff {
        utc_minute: 1439,
        offset_minutes: 120,
    };
    assert_eq!(request.evaluate(), Ok(119));
}

#[test]
fn bank_cutoff_utc_minute_below_minimum() {
    let request = BankCutoff {
        utc_minute: -1,
        offset_minutes: 120,
    };
    assert_eq!(
        request.evaluate(),
        Err(BankCutoffError::UtcMinuteOutsideRange)
    );
}

#[test]
fn bank_cutoff_utc_minute_above_maximum() {
    let request = BankCutoff {
        utc_minute: 1440,
        offset_minutes: 120,
    };
    assert_eq!(
        request.evaluate(),
        Err(BankCutoffError::UtcMinuteOutsideRange)
    );
}

#[test]
fn bank_cutoff_offset_minutes_lower_limit() {
    let request = BankCutoff {
        utc_minute: 1380,
        offset_minutes: 0,
    };
    assert_eq!(request.evaluate(), Ok(1380));
}

#[test]
fn bank_cutoff_offset_minutes_upper_limit() {
    let request = BankCutoff {
        utc_minute: 1380,
        offset_minutes: 840,
    };
    assert_eq!(request.evaluate(), Ok(780));
}

#[test]
fn bank_cutoff_offset_minutes_below_minimum() {
    let request = BankCutoff {
        utc_minute: 1380,
        offset_minutes: -1,
    };
    assert_eq!(
        request.evaluate(),
        Err(BankCutoffError::OffsetMinutesOutsideRange)
    );
}

#[test]
fn bank_cutoff_offset_minutes_above_maximum() {
    let request = BankCutoff {
        utc_minute: 1380,
        offset_minutes: 841,
    };
    assert_eq!(
        request.evaluate(),
        Err(BankCutoffError::OffsetMinutesOutsideRange)
    );
}

#[test]
fn wire_bundles_worked_example() {
    let request = WireBundles {
        transfers: 501,
        per_file: 100,
    };
    assert_eq!(request.evaluate(), Ok(6));
}

#[test]
fn wire_bundles_transfers_lower_limit() {
    let request = WireBundles {
        transfers: 0,
        per_file: 100,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn wire_bundles_transfers_upper_limit() {
    let request = WireBundles {
        transfers: 5000,
        per_file: 100,
    };
    assert_eq!(request.evaluate(), Ok(50));
}

#[test]
fn wire_bundles_transfers_below_minimum() {
    let request = WireBundles {
        transfers: -1,
        per_file: 100,
    };
    assert_eq!(
        request.evaluate(),
        Err(WireBundlesError::TransfersOutsideRange)
    );
}

#[test]
fn wire_bundles_transfers_above_maximum() {
    let request = WireBundles {
        transfers: 5001,
        per_file: 100,
    };
    assert_eq!(
        request.evaluate(),
        Err(WireBundlesError::TransfersOutsideRange)
    );
}

#[test]
fn wire_bundles_per_file_lower_limit() {
    let request = WireBundles {
        transfers: 501,
        per_file: 1,
    };
    assert_eq!(request.evaluate(), Ok(501));
}

#[test]
fn wire_bundles_per_file_upper_limit() {
    let request = WireBundles {
        transfers: 501,
        per_file: 250,
    };
    assert_eq!(request.evaluate(), Ok(3));
}

#[test]
fn wire_bundles_per_file_below_minimum() {
    let request = WireBundles {
        transfers: 501,
        per_file: 0,
    };
    assert_eq!(
        request.evaluate(),
        Err(WireBundlesError::PerFileOutsideRange)
    );
}

#[test]
fn wire_bundles_per_file_above_maximum() {
    let request = WireBundles {
        transfers: 501,
        per_file: 251,
    };
    assert_eq!(
        request.evaluate(),
        Err(WireBundlesError::PerFileOutsideRange)
    );
}

#[test]
fn reserve_delta_worked_example() {
    let request = ReserveDelta {
        target_reserve: 7000,
        held_cents: 7200,
    };
    assert_eq!(request.evaluate(), Ok(-200));
}

#[test]
fn reserve_delta_target_reserve_lower_limit() {
    let request = ReserveDelta {
        target_reserve: 0,
        held_cents: 7200,
    };
    assert_eq!(request.evaluate(), Ok(-7200));
}

#[test]
fn reserve_delta_target_reserve_upper_limit() {
    let request = ReserveDelta {
        target_reserve: 900000,
        held_cents: 7200,
    };
    assert_eq!(request.evaluate(), Ok(892800));
}

#[test]
fn reserve_delta_target_reserve_below_minimum() {
    let request = ReserveDelta {
        target_reserve: -1,
        held_cents: 7200,
    };
    assert_eq!(
        request.evaluate(),
        Err(ReserveDeltaError::TargetReserveOutsideRange)
    );
}

#[test]
fn reserve_delta_target_reserve_above_maximum() {
    let request = ReserveDelta {
        target_reserve: 900001,
        held_cents: 7200,
    };
    assert_eq!(
        request.evaluate(),
        Err(ReserveDeltaError::TargetReserveOutsideRange)
    );
}

#[test]
fn reserve_delta_held_cents_lower_limit() {
    let request = ReserveDelta {
        target_reserve: 7000,
        held_cents: 0,
    };
    assert_eq!(request.evaluate(), Ok(7000));
}

#[test]
fn reserve_delta_held_cents_upper_limit() {
    let request = ReserveDelta {
        target_reserve: 7000,
        held_cents: 900000,
    };
    assert_eq!(request.evaluate(), Ok(-893000));
}

#[test]
fn reserve_delta_held_cents_below_minimum() {
    let request = ReserveDelta {
        target_reserve: 7000,
        held_cents: -1,
    };
    assert_eq!(
        request.evaluate(),
        Err(ReserveDeltaError::HeldCentsOutsideRange)
    );
}

#[test]
fn reserve_delta_held_cents_above_maximum() {
    let request = ReserveDelta {
        target_reserve: 7000,
        held_cents: 900001,
    };
    assert_eq!(
        request.evaluate(),
        Err(ReserveDeltaError::HeldCentsOutsideRange)
    );
}

#[test]
fn reconcile_net_worked_example() {
    let request = ReconcileNet {
        credits: 98000,
        reversals: 2500,
        bank_fee: 120,
    };
    assert_eq!(request.evaluate(), Ok(95380));
}

#[test]
fn reconcile_net_credits_lower_limit() {
    let request = ReconcileNet {
        credits: 0,
        reversals: 2500,
        bank_fee: 120,
    };
    assert_eq!(request.evaluate(), Ok(-2620));
}

#[test]
fn reconcile_net_credits_upper_limit() {
    let request = ReconcileNet {
        credits: 5000000,
        reversals: 2500,
        bank_fee: 120,
    };
    assert_eq!(request.evaluate(), Ok(4997380));
}

#[test]
fn reconcile_net_credits_below_minimum() {
    let request = ReconcileNet {
        credits: -1,
        reversals: 2500,
        bank_fee: 120,
    };
    assert_eq!(
        request.evaluate(),
        Err(ReconcileNetError::CreditsOutsideRange)
    );
}

#[test]
fn reconcile_net_credits_above_maximum() {
    let request = ReconcileNet {
        credits: 5000001,
        reversals: 2500,
        bank_fee: 120,
    };
    assert_eq!(
        request.evaluate(),
        Err(ReconcileNetError::CreditsOutsideRange)
    );
}

#[test]
fn reconcile_net_reversals_lower_limit() {
    let request = ReconcileNet {
        credits: 98000,
        reversals: 0,
        bank_fee: 120,
    };
    assert_eq!(request.evaluate(), Ok(97880));
}

#[test]
fn reconcile_net_reversals_upper_limit() {
    let request = ReconcileNet {
        credits: 98000,
        reversals: 1000000,
        bank_fee: 120,
    };
    assert_eq!(request.evaluate(), Ok(-902120));
}

#[test]
fn reconcile_net_reversals_below_minimum() {
    let request = ReconcileNet {
        credits: 98000,
        reversals: -1,
        bank_fee: 120,
    };
    assert_eq!(
        request.evaluate(),
        Err(ReconcileNetError::ReversalsOutsideRange)
    );
}

#[test]
fn reconcile_net_reversals_above_maximum() {
    let request = ReconcileNet {
        credits: 98000,
        reversals: 1000001,
        bank_fee: 120,
    };
    assert_eq!(
        request.evaluate(),
        Err(ReconcileNetError::ReversalsOutsideRange)
    );
}

#[test]
fn reconcile_net_bank_fee_lower_limit() {
    let request = ReconcileNet {
        credits: 98000,
        reversals: 2500,
        bank_fee: 0,
    };
    assert_eq!(request.evaluate(), Ok(95500));
}

#[test]
fn reconcile_net_bank_fee_upper_limit() {
    let request = ReconcileNet {
        credits: 98000,
        reversals: 2500,
        bank_fee: 100000,
    };
    assert_eq!(request.evaluate(), Ok(-4500));
}

#[test]
fn reconcile_net_bank_fee_below_minimum() {
    let request = ReconcileNet {
        credits: 98000,
        reversals: 2500,
        bank_fee: -1,
    };
    assert_eq!(
        request.evaluate(),
        Err(ReconcileNetError::BankFeeOutsideRange)
    );
}

#[test]
fn reconcile_net_bank_fee_above_maximum() {
    let request = ReconcileNet {
        credits: 98000,
        reversals: 2500,
        bank_fee: 100001,
    };
    assert_eq!(
        request.evaluate(),
        Err(ReconcileNetError::BankFeeOutsideRange)
    );
}
