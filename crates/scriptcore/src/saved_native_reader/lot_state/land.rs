//! Bare land and basements use global rates from LotSettings.ini. No installed price
//! is compiled into the host.
use oh_dbpf::Tgi;
use std::sync::OnceLock;

const SETTINGS: Tgi = Tgi {
    type_id: 0x1f88_6ead,
    group: 0,
    instance: 0x6743_4b8c_8f27_268d,
};

fn rate(bytes: &[u8], section: &str, name: &str) -> Option<f32> {
    let mut selected = false;
    let mut result = None;
    for line in std::str::from_utf8(bytes)
        .ok()?
        .trim_start_matches('\u{feff}')
        .lines()
    {
        let line = line.split([';', '#', '/']).next()?.trim();
        if line.starts_with('[') {
            let title = line
                .strip_prefix('[')
                .and_then(|line| line.strip_suffix(']'));
            selected = title.is_some_and(|title| title.eq_ignore_ascii_case(section));
        } else if selected {
            if let Some((key, value)) = line.split_once('=') {
                if key.trim().eq_ignore_ascii_case(name) {
                    result = value.trim().parse().ok();
                }
            }
        }
    }
    result
}

pub(super) fn installed_rate() -> f32 {
    static RATE: OnceLock<f32> = OnceLock::new();
    if let Some(&price) = RATE.get() {
        return price;
    }
    // Before installation, an unsuccessful lookup must not poison the cache.
    let Ok(data) = crate::resources::find_installed_resource(SETTINGS) else {
        return 1.0;
    };
    *RATE.get_or_init(|| {
        let price = |data| rate(data, "LotWorth", "LotWorthPerUnitLandArea");
        data.as_deref().and_then(price).unwrap_or(1.0)
    })
}

/// The price of one dug tile without its floor.
pub(crate) fn basement_rate() -> Option<f32> {
    static RATE: OnceLock<Option<f32>> = OnceLock::new();
    if let Some(&price) = RATE.get() {
        return price;
    }
    let data = crate::resources::find_installed_resource(SETTINGS).ok()?;
    let price = |data| rate(data, "ToolCosts", "CostPerBasementTile");
    *RATE.get_or_init(|| data.as_deref().and_then(price))
}

pub(super) fn value([width, depth]: [u32; 2], price: f32) -> i32 {
    let area = width.wrapping_mul(depth) as i32;
    let rounded = (area as f32 * price).round_ties_even();
    // FISTP stores the integer indefinite value on an invalid conversion.
    if (-2147483648.0..2147483648.0).contains(&rounded) {
        rounded as i32
    } else {
        i32::MIN
    }
}

pub(crate) fn worth(id: u64) -> i32 {
    super::kind(id, "World_GetEmptyLotWorth", |lot| lot.dimensions)
        .flatten()
        .map_or(0, |dimensions| value(dimensions, installed_rate()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn land_rate_is_scoped_and_rounds_after_single_precision_multiplication() {
        let example=b"[Another]\nLotWorthPerUnitLandArea=1\n[lotworth]\nLotWorthPerUnitLandArea = 2.5 ; example\n[ToolCosts]\nLotWorthPerUnitLandArea=0\nCostPerBasementTile=25.0";
        assert_eq!(rate(example, "ToolCosts", "CostPerBasementTile"), Some(25.));
        assert_eq!(rate(example, "LotWorth", "CostPerBasementTile"), None);
        let price = rate(example, "LotWorth", "LotWorthPerUnitLandArea").unwrap();
        assert_eq!(value([1, 1], price), 2);
        assert_eq!(value([1, 3], price), 8);
        assert_eq!(value([2, 4], price), 20);
        assert_eq!(value([65536, 65536], price), 0);
        assert_eq!(value([1, 1], f32::NAN), i32::MIN);
        assert_eq!(value([1, 1], f32::INFINITY), i32::MIN);
    }
}
