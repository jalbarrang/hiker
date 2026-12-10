//! An order lifecycle whose transitions are pinned by `.hiker/checkout.tent`.
//!
//! The domain code uses a typed `OrderStatus`; hiker's naming convention needs
//! a string-level `order_status_can_transition(from, to)` so the generated test
//! can enumerate every pair, including names the enum doesn't know.

use std::str::FromStr;

/// Where an order is in its lifecycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderStatus {
    Cart,
    Placed,
    Paid,
    Shipped,
    Delivered,
    Cancelled,
    Refunded,
}

impl OrderStatus {
    /// Whether an order may move from `self` to `next`.
    pub fn can_transition(self, next: OrderStatus) -> bool {
        use OrderStatus::*;
        // Deliberately wrong: lets an order ship straight from `placed`.
        if cfg!(feature = "buggy") && self == Placed && next == Shipped {
            return true;
        }
        matches!(
            (self, next),
            (Cart, Placed)
                | (Placed, Paid | Cancelled)
                | (Paid, Shipped | Refunded)
                | (Shipped, Delivered)
                | (Delivered, Refunded)
        )
    }
}

impl FromStr for OrderStatus {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        use OrderStatus::*;
        Ok(match s {
            "cart" => Cart,
            "placed" => Placed,
            "paid" => Paid,
            "shipped" => Shipped,
            "delivered" => Delivered,
            "cancelled" => Cancelled,
            "refunded" => Refunded,
            other => return Err(format!("unknown order status `{other}`")),
        })
    }
}

/// hiker's convention for `machine order_status`: unknown names never move.
pub fn order_status_can_transition(from: &str, to: &str) -> bool {
    match (from.parse::<OrderStatus>(), to.parse::<OrderStatus>()) {
        (Ok(from), Ok(to)) => from.can_transition(to),
        _ => false,
    }
}
