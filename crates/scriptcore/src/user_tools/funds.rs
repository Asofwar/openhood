//! The family pays for what the hand buys and gets money for what it sells.
//!
//! Ask without the reader or manager lock: the scripts answer. The answer of
//! `FamilyFundsCanBeCharged` holds for the whole life of a command, so a free
//! command records a price of zero. See `docs/scriptcore/UserToolCommands.md`.

use super::events;
use oh_dbpf::Tgi;

const QUERY_AVAILABLE: u32 = 49;
const MAKE_CHANGE: u32 = 50;
const CAN_BE_CHARGED: u32 = 51;

fn charged() -> bool {
    events::ask(CAN_BE_CHARGED) == 1
}

/// The part of a unit stays aside, but the family must have the whole ones.
fn affordable(price: f32) -> bool {
    price <= 0. || f64::from(events::ask(QUERY_AVAILABLE)) >= f64::from(price.trunc())
}

/// What the family pays for a new object. `None` refuses the purchase.
pub(crate) fn purchase(key: Option<Tgi>) -> Option<f32> {
    let price = price(key);
    if !charged() {
        return Some(0.);
    }
    affordable(price).then_some(price)
}

/// What the family pays for a sale, which is never above zero.
pub(crate) fn sale(id: u64, key: Option<Tgi>, script: bool) -> f32 {
    if !charged() {
        return 0.;
    }
    let value = if script {
        depreciated_value(id) as f32
    } else {
        price(key)
    };
    0. - value
}

pub(crate) fn make_change(amount: i32) {
    events::world(MAKE_CHANGE, 0, i64::from(amount) as u64);
}

/// The original adds up a cost list for a room plan, which is not understood
/// yet. Until then a plan and the room made of it cost nothing.
pub(crate) fn blueprint_is_free(lot: u64) {
    eprintln!("BUILD_BUY_FREE reason=blueprint lot={lot:016X}");
}

#[cfg(not(test))]
fn price(key: Option<Tgi>) -> f32 {
    key.and_then(crate::catalog_products::object_price)
        .unwrap_or(0.)
}

#[cfg(not(test))]
fn depreciated_value(id: u64) -> i32 {
    crate::script_events::depreciated_value(id).unwrap_or(0)
}

#[cfg(test)]
thread_local! {
    /// The catalog price and the depreciated value that this test thread sees.
    pub(crate) static TEST_PRICES: std::cell::Cell<Option<(f32, i32)>> =
        const { std::cell::Cell::new(None) };
}

#[cfg(test)]
fn price(key: Option<Tgi>) -> f32 {
    TEST_PRICES.get().map_or_else(
        || {
            key.and_then(crate::catalog_products::object_price)
                .unwrap_or(0.)
        },
        |prices| prices.0,
    )
}

#[cfg(test)]
fn depreciated_value(id: u64) -> i32 {
    TEST_PRICES.get().map_or_else(
        || crate::script_events::depreciated_value(id).unwrap_or(0),
        |prices| prices.1,
    )
}
