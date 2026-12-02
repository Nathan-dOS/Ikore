---
type: component
id: con_01JDXK3M9Q7Z4V8B2N6C5T1R0A
title: Order billing
region: src/billing
---
## Purpose

Order billing calculates the final amount due including shipping.

contracts:: [[billing/decisions]]

## Stars

> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0B · behavior
> Shipping is added to the item subtotal when calculating an order total.
> coordinates: `src/billing/order.py` · symbol: `billing.order.Order.total` · fp: `return subtotal + shipping`
> affects:: [[billing/decisions]]

> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0C · test
> Verifies that an order total combines item prices and shipping charges.
> coordinates: `src/billing/order.py` · symbol: `billing.order.test_total_includes_shipping` · fp: `assert order.total() == 125`
> also: `src/billing/order.rs` · symbol: `crate::billing::Order::total` · fp: `self.subtotal_cents + self.shipping_cents`
> tested-by:: [[billing/decisions]]

## Human notes

Review carrier surcharges before changing the rounding behavior.
