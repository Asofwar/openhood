//! The family pays for what the hand buys and gets money for what it sells.
//!
//! Ask without the reader or manager lock: the scripts answer. The answer of
//! `FamilyFundsCanBeCharged` holds for the whole life of a command, so a free
//! command records a price of zero. See `docs/scriptcore/UserToolCommands.md`.

use super::events;
use oh_dbpf::Tgi;
use std::{collections::BTreeSet, sync::Mutex};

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
    let price = price_of(key);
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
        depreciated_value(id).unwrap_or_else(|| {
            unknown(key, "script");
            0
        }) as f32
    } else {
        price_of(key)
    };
    0. - value
}

pub(crate) fn make_change(amount: i32) {
    events::world(MAKE_CHANGE, 0, i64::from(amount) as u64);
}

/// What the family pays for an edit of a building. `edit` adds up the prices
/// that it is given for the products; what it takes away counts below zero.
pub(crate) fn price(edit: impl FnOnce(&dyn Fn(Tgi) -> f32) -> anyhow::Result<f32>) -> f32 {
    if !charged() {
        return 0.;
    }
    edit(&|key| price_of(Some(key)))
        .and_then(|price| {
            anyhow::ensure!(price.is_finite(), "the price is not a number");
            Ok(price)
        })
        .unwrap_or_else(|error| {
            eprintln!(
                "BUILD_BUY_PRICE_UNKNOWN source=structure error=\"{error:#}\" Counted as zero."
            );
            0.
        })
}

/// The same before the edit is made. `None` refuses it, and the scripts know.
pub(crate) fn charge(
    point: [f32; 3],
    edit: impl FnOnce(&dyn Fn(Tgi) -> f32) -> anyhow::Result<f32>,
) -> Option<f32> {
    let price = price(edit);
    if !affordable(price) {
        events::cannot_afford(point);
        return None;
    }
    Some(price)
}

/// A price that is not a number would stay in the money put aside for good.
fn price_of(key: Option<Tgi>) -> f32 {
    catalog_price(key)
        .filter(|price| price.is_finite())
        .unwrap_or_else(|| {
            unknown(key, "catalog");
            0.
        })
}

/// Reports a missing price once for each product and source.
pub(crate) fn unknown(key: Option<Tgi>, source: &'static str) -> bool {
    static REPORTED: Mutex<BTreeSet<(Option<Tgi>, &'static str)>> = Mutex::new(BTreeSet::new());
    let first = REPORTED
        .lock()
        .is_ok_and(|mut reported| reported.insert((key, source)));
    if first {
        let name = key.map_or_else(|| "none".to_owned(), |key| key.to_string());
        eprintln!("BUILD_BUY_PRICE_UNKNOWN source={source} product={name} Counted as zero.");
    }
    first
}

#[cfg(not(test))]
fn catalog_price(key: Option<Tgi>) -> Option<f32> {
    crate::catalog_products::object_price(key?)
}

#[cfg(not(test))]
fn depreciated_value(id: u64) -> Option<i32> {
    crate::script_events::depreciated_value(id)
}

#[cfg(test)]
thread_local! {
    /// The catalog price and the depreciated value that this test thread sees.
    pub(crate) static TEST_PRICES: std::cell::Cell<Option<(f32, i32)>> =
        const { std::cell::Cell::new(None) };
}

#[cfg(test)]
fn catalog_price(key: Option<Tgi>) -> Option<f32> {
    match TEST_PRICES.get() {
        Some((price, _)) => Some(price),
        None => crate::catalog_products::object_price(key?),
    }
}

#[cfg(test)]
fn depreciated_value(id: u64) -> Option<i32> {
    match TEST_PRICES.get() {
        Some((_, value)) => Some(value),
        None => crate::script_events::depreciated_value(id),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_price_is_reported_once_for_each_product() {
        let key = |instance| {
            Some(Tgi {
                type_id: 0x319E_4F1D,
                group: 0xF00D,
                instance,
            })
        };
        assert!(unknown(key(1), "catalog"));
        assert!(!unknown(key(1), "catalog"));
        assert!(unknown(key(1), "script"));
        assert!(unknown(key(2), "catalog"));
    }
}
