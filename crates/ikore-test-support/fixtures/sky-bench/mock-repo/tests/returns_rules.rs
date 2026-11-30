use parcel_clearinghouse::returns::*;
#[test]
fn refund_window_worked_example() {
    let request = RefundWindow {
        sale_day: 40,
        grace_days: 14,
    };
    assert_eq!(request.evaluate(), Ok(54));
}

#[test]
fn refund_window_sale_day_lower_limit() {
    let request = RefundWindow {
        sale_day: 0,
        grace_days: 14,
    };
    assert_eq!(request.evaluate(), Ok(14));
}

#[test]
fn refund_window_sale_day_upper_limit() {
    let request = RefundWindow {
        sale_day: 3650,
        grace_days: 14,
    };
    assert_eq!(request.evaluate(), Ok(3664));
}

#[test]
fn refund_window_sale_day_below_minimum() {
    let request = RefundWindow {
        sale_day: -1,
        grace_days: 14,
    };
    assert_eq!(
        request.evaluate(),
        Err(RefundWindowError::SaleDayOutsideRange)
    );
}

#[test]
fn refund_window_sale_day_above_maximum() {
    let request = RefundWindow {
        sale_day: 3651,
        grace_days: 14,
    };
    assert_eq!(
        request.evaluate(),
        Err(RefundWindowError::SaleDayOutsideRange)
    );
}

#[test]
fn refund_window_grace_days_lower_limit() {
    let request = RefundWindow {
        sale_day: 40,
        grace_days: 1,
    };
    assert_eq!(request.evaluate(), Ok(41));
}

#[test]
fn refund_window_grace_days_upper_limit() {
    let request = RefundWindow {
        sale_day: 40,
        grace_days: 60,
    };
    assert_eq!(request.evaluate(), Ok(100));
}

#[test]
fn refund_window_grace_days_below_minimum() {
    let request = RefundWindow {
        sale_day: 40,
        grace_days: 0,
    };
    assert_eq!(
        request.evaluate(),
        Err(RefundWindowError::GraceDaysOutsideRange)
    );
}

#[test]
fn refund_window_grace_days_above_maximum() {
    let request = RefundWindow {
        sale_day: 40,
        grace_days: 61,
    };
    assert_eq!(
        request.evaluate(),
        Err(RefundWindowError::GraceDaysOutsideRange)
    );
}

#[test]
fn restock_fee_worked_example() {
    let request = RestockFee {
        paid_cents: 2399,
        fee_percent: 12,
    };
    assert_eq!(request.evaluate(), Ok(287));
}

#[test]
fn restock_fee_paid_cents_lower_limit() {
    let request = RestockFee {
        paid_cents: 0,
        fee_percent: 12,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn restock_fee_paid_cents_upper_limit() {
    let request = RestockFee {
        paid_cents: 500000,
        fee_percent: 12,
    };
    assert_eq!(request.evaluate(), Ok(60000));
}

#[test]
fn restock_fee_paid_cents_below_minimum() {
    let request = RestockFee {
        paid_cents: -1,
        fee_percent: 12,
    };
    assert_eq!(
        request.evaluate(),
        Err(RestockFeeError::PaidCentsOutsideRange)
    );
}

#[test]
fn restock_fee_paid_cents_above_maximum() {
    let request = RestockFee {
        paid_cents: 500001,
        fee_percent: 12,
    };
    assert_eq!(
        request.evaluate(),
        Err(RestockFeeError::PaidCentsOutsideRange)
    );
}

#[test]
fn restock_fee_fee_percent_lower_limit() {
    let request = RestockFee {
        paid_cents: 2399,
        fee_percent: 0,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn restock_fee_fee_percent_upper_limit() {
    let request = RestockFee {
        paid_cents: 2399,
        fee_percent: 35,
    };
    assert_eq!(request.evaluate(), Ok(839));
}

#[test]
fn restock_fee_fee_percent_below_minimum() {
    let request = RestockFee {
        paid_cents: 2399,
        fee_percent: -1,
    };
    assert_eq!(
        request.evaluate(),
        Err(RestockFeeError::FeePercentOutsideRange)
    );
}

#[test]
fn restock_fee_fee_percent_above_maximum() {
    let request = RestockFee {
        paid_cents: 2399,
        fee_percent: 36,
    };
    assert_eq!(
        request.evaluate(),
        Err(RestockFeeError::FeePercentOutsideRange)
    );
}

#[test]
fn usable_stock_worked_example() {
    let request = UsableStock {
        received_units: 50,
        damaged_units: 7,
        reserved_units: 4,
    };
    assert_eq!(request.evaluate(), Ok(39));
}

#[test]
fn usable_stock_received_units_lower_limit() {
    let request = UsableStock {
        received_units: 0,
        damaged_units: 7,
        reserved_units: 4,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn usable_stock_received_units_upper_limit() {
    let request = UsableStock {
        received_units: 2000,
        damaged_units: 7,
        reserved_units: 4,
    };
    assert_eq!(request.evaluate(), Ok(1989));
}

#[test]
fn usable_stock_received_units_below_minimum() {
    let request = UsableStock {
        received_units: -1,
        damaged_units: 7,
        reserved_units: 4,
    };
    assert_eq!(
        request.evaluate(),
        Err(UsableStockError::ReceivedUnitsOutsideRange)
    );
}

#[test]
fn usable_stock_received_units_above_maximum() {
    let request = UsableStock {
        received_units: 2001,
        damaged_units: 7,
        reserved_units: 4,
    };
    assert_eq!(
        request.evaluate(),
        Err(UsableStockError::ReceivedUnitsOutsideRange)
    );
}

#[test]
fn usable_stock_damaged_units_lower_limit() {
    let request = UsableStock {
        received_units: 50,
        damaged_units: 0,
        reserved_units: 4,
    };
    assert_eq!(request.evaluate(), Ok(46));
}

#[test]
fn usable_stock_damaged_units_upper_limit() {
    let request = UsableStock {
        received_units: 50,
        damaged_units: 2000,
        reserved_units: 4,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn usable_stock_damaged_units_below_minimum() {
    let request = UsableStock {
        received_units: 50,
        damaged_units: -1,
        reserved_units: 4,
    };
    assert_eq!(
        request.evaluate(),
        Err(UsableStockError::DamagedUnitsOutsideRange)
    );
}

#[test]
fn usable_stock_damaged_units_above_maximum() {
    let request = UsableStock {
        received_units: 50,
        damaged_units: 2001,
        reserved_units: 4,
    };
    assert_eq!(
        request.evaluate(),
        Err(UsableStockError::DamagedUnitsOutsideRange)
    );
}

#[test]
fn usable_stock_reserved_units_lower_limit() {
    let request = UsableStock {
        received_units: 50,
        damaged_units: 7,
        reserved_units: 0,
    };
    assert_eq!(request.evaluate(), Ok(43));
}

#[test]
fn usable_stock_reserved_units_upper_limit() {
    let request = UsableStock {
        received_units: 50,
        damaged_units: 7,
        reserved_units: 500,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn usable_stock_reserved_units_below_minimum() {
    let request = UsableStock {
        received_units: 50,
        damaged_units: 7,
        reserved_units: -1,
    };
    assert_eq!(
        request.evaluate(),
        Err(UsableStockError::ReservedUnitsOutsideRange)
    );
}

#[test]
fn usable_stock_reserved_units_above_maximum() {
    let request = UsableStock {
        received_units: 50,
        damaged_units: 7,
        reserved_units: 501,
    };
    assert_eq!(
        request.evaluate(),
        Err(UsableStockError::ReservedUnitsOutsideRange)
    );
}

#[test]
fn pickup_cycles_worked_example() {
    let request = PickupCycles {
        reverse_bags: 29,
        capacity_bags: 7,
    };
    assert_eq!(request.evaluate(), Ok(5));
}

#[test]
fn pickup_cycles_reverse_bags_lower_limit() {
    let request = PickupCycles {
        reverse_bags: 0,
        capacity_bags: 7,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn pickup_cycles_reverse_bags_upper_limit() {
    let request = PickupCycles {
        reverse_bags: 250,
        capacity_bags: 7,
    };
    assert_eq!(request.evaluate(), Ok(36));
}

#[test]
fn pickup_cycles_reverse_bags_below_minimum() {
    let request = PickupCycles {
        reverse_bags: -1,
        capacity_bags: 7,
    };
    assert_eq!(
        request.evaluate(),
        Err(PickupCyclesError::ReverseBagsOutsideRange)
    );
}

#[test]
fn pickup_cycles_reverse_bags_above_maximum() {
    let request = PickupCycles {
        reverse_bags: 251,
        capacity_bags: 7,
    };
    assert_eq!(
        request.evaluate(),
        Err(PickupCyclesError::ReverseBagsOutsideRange)
    );
}

#[test]
fn pickup_cycles_capacity_bags_lower_limit() {
    let request = PickupCycles {
        reverse_bags: 29,
        capacity_bags: 1,
    };
    assert_eq!(request.evaluate(), Ok(29));
}

#[test]
fn pickup_cycles_capacity_bags_upper_limit() {
    let request = PickupCycles {
        reverse_bags: 29,
        capacity_bags: 25,
    };
    assert_eq!(request.evaluate(), Ok(2));
}

#[test]
fn pickup_cycles_capacity_bags_below_minimum() {
    let request = PickupCycles {
        reverse_bags: 29,
        capacity_bags: 0,
    };
    assert_eq!(
        request.evaluate(),
        Err(PickupCyclesError::CapacityBagsOutsideRange)
    );
}

#[test]
fn pickup_cycles_capacity_bags_above_maximum() {
    let request = PickupCycles {
        reverse_bags: 29,
        capacity_bags: 26,
    };
    assert_eq!(
        request.evaluate(),
        Err(PickupCyclesError::CapacityBagsOutsideRange)
    );
}

#[test]
fn credit_ceiling_worked_example() {
    let request = CreditCeiling {
        paid_amount: 2000,
        prior_credit: 450,
        deduction: 150,
    };
    assert_eq!(request.evaluate(), Ok(1400));
}

#[test]
fn credit_ceiling_paid_amount_lower_limit() {
    let request = CreditCeiling {
        paid_amount: 0,
        prior_credit: 450,
        deduction: 150,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn credit_ceiling_paid_amount_upper_limit() {
    let request = CreditCeiling {
        paid_amount: 750000,
        prior_credit: 450,
        deduction: 150,
    };
    assert_eq!(request.evaluate(), Ok(749400));
}

#[test]
fn credit_ceiling_paid_amount_below_minimum() {
    let request = CreditCeiling {
        paid_amount: -1,
        prior_credit: 450,
        deduction: 150,
    };
    assert_eq!(
        request.evaluate(),
        Err(CreditCeilingError::PaidAmountOutsideRange)
    );
}

#[test]
fn credit_ceiling_paid_amount_above_maximum() {
    let request = CreditCeiling {
        paid_amount: 750001,
        prior_credit: 450,
        deduction: 150,
    };
    assert_eq!(
        request.evaluate(),
        Err(CreditCeilingError::PaidAmountOutsideRange)
    );
}

#[test]
fn credit_ceiling_prior_credit_lower_limit() {
    let request = CreditCeiling {
        paid_amount: 2000,
        prior_credit: 0,
        deduction: 150,
    };
    assert_eq!(request.evaluate(), Ok(1850));
}

#[test]
fn credit_ceiling_prior_credit_upper_limit() {
    let request = CreditCeiling {
        paid_amount: 2000,
        prior_credit: 750000,
        deduction: 150,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn credit_ceiling_prior_credit_below_minimum() {
    let request = CreditCeiling {
        paid_amount: 2000,
        prior_credit: -1,
        deduction: 150,
    };
    assert_eq!(
        request.evaluate(),
        Err(CreditCeilingError::PriorCreditOutsideRange)
    );
}

#[test]
fn credit_ceiling_prior_credit_above_maximum() {
    let request = CreditCeiling {
        paid_amount: 2000,
        prior_credit: 750001,
        deduction: 150,
    };
    assert_eq!(
        request.evaluate(),
        Err(CreditCeilingError::PriorCreditOutsideRange)
    );
}

#[test]
fn credit_ceiling_deduction_lower_limit() {
    let request = CreditCeiling {
        paid_amount: 2000,
        prior_credit: 450,
        deduction: 0,
    };
    assert_eq!(request.evaluate(), Ok(1550));
}

#[test]
fn credit_ceiling_deduction_upper_limit() {
    let request = CreditCeiling {
        paid_amount: 2000,
        prior_credit: 450,
        deduction: 100000,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn credit_ceiling_deduction_below_minimum() {
    let request = CreditCeiling {
        paid_amount: 2000,
        prior_credit: 450,
        deduction: -1,
    };
    assert_eq!(
        request.evaluate(),
        Err(CreditCeilingError::DeductionOutsideRange)
    );
}

#[test]
fn credit_ceiling_deduction_above_maximum() {
    let request = CreditCeiling {
        paid_amount: 2000,
        prior_credit: 450,
        deduction: 100001,
    };
    assert_eq!(
        request.evaluate(),
        Err(CreditCeilingError::DeductionOutsideRange)
    );
}
