use std::fmt;

macro_rules! log_event {
    ($name:expr) => {
        let _ = $name;
    };
}

pub struct Order {
    pub subtotal_cents: i64,
    pub shipping_cents: i64,
}

impl Order {
    pub fn total(&self) -> i64 {
        self.subtotal_cents + self.shipping_cents
    }
}

impl fmt::Display for Order {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        log_event!("order_display");
        write!(f, "Order({})", self.total())
    }
}

#[cfg(test)]
mod tests {
    use super::Order;

    #[test]
    fn total_adds_shipping() {
        let order = Order {
            subtotal_cents: 100,
            shipping_cents: 25,
        };
        assert_eq!(order.total(), 125);
    }
}
