//! Lot foundations used by both routing and terrain queries.

use std::{collections::HashMap, sync::Mutex};

use anyhow::Result;
use oh_dbpf::Package;
use oh_formats::lot::{self, floors::DeckFoundationLayer};

use crate::route_plan::Unsupported;

#[cfg(test)]
mod tests;

/// The lot's optional grid and its resolved catalog products. Absent and
/// unreadable resources have different semantics.
pub(crate) struct Deck {
    bytes: Result<Option<Vec<u8>>, Unsupported>,
    levels: [i32; 2],
    products: Mutex<HashMap<i32, Option<u32>>>,
}

impl Deck {
    pub(crate) fn read(package: &Package, id: u64, size: [u32; 2], levels: [i32; 2]) -> Self {
        let key = lot::floors::deck_foundation_key(id);
        let bytes = package
            .entries()
            .iter()
            .find(|entry| entry.tgi == key)
            .map(|entry| {
                let bytes = package.read(entry).map_err(|_| Unsupported)?;
                let grid = DeckFoundationLayer::parse(&bytes).map_err(|_| Unsupported)?;
                let count = i64::from(levels[1]) - i64::from(levels[0]) + 1;
                if grid.dimensions()
                    != [
                        size[0],
                        size[1],
                        u32::try_from(count).map_err(|_| Unsupported)?,
                    ]
                {
                    return Err(Unsupported);
                }
                Ok(bytes.into_owned())
            })
            .transpose();
        Self {
            bytes,
            levels,
            products: Mutex::default(),
        }
    }

    fn layer(&self) -> Result<Option<DeckFoundationLayer<'_>>, Unsupported> {
        self.bytes
            .as_ref()
            .map_err(|_| Unsupported)?
            .as_deref()
            .map(DeckFoundationLayer::parse)
            .transpose()
            .map_err(|_| Unsupported)
    }

    #[cfg(test)]
    pub(crate) fn cache_kind(&self, product: i32, kind: Option<u32>) {
        self.products.lock().unwrap().insert(product, kind);
    }

    fn kind(&self, product: i32) -> Result<Option<u32>> {
        if let Some(&kind) = self
            .products
            .lock()
            .map_err(|_| anyhow::anyhow!("foundation cache poisoned"))?
            .get(&product)
        {
            return Ok(kind);
        }
        #[cfg(native_stubs)]
        {
            let kind = crate::saved_native_reader::foundation_kind(product)?;
            self.products
                .lock()
                .map_err(|_| anyhow::anyhow!("foundation cache poisoned"))?
                .insert(product, kind);
            Ok(kind)
        }
        #[cfg(not(native_stubs))]
        anyhow::bail!("foundation catalog unavailable")
    }

    /// Product kind shared by all four sectors of a tile.
    pub(crate) fn material(&self, tile: [i32; 2], level: i32) -> Result<Option<u32>, Unsupported> {
        self.sector_material(tile, level, 15, false)
    }

    pub(crate) fn sector_material(
        &self,
        [x, z]: [i32; 2],
        level: i32,
        mask: u8,
        any: bool,
    ) -> Result<Option<u32>, Unsupported> {
        let Some(layer) = self.layer()? else {
            return Ok(None);
        };
        if level < self.levels[0] || level > self.levels[1] {
            return Ok(None);
        }
        let cell = FoundationCell {
            x: x as i8,
            z: z as i8,
            level: level as i8,
            mask,
        };
        cell_kind(&layer, self.levels, cell, any, &mut |product| {
            self.kind(product)
        })
        .map_err(|_| Unsupported)
    }

    /// A deck excludes pool and fountain products. A missing catalog record
    /// for a present product cannot identify any of the excluded kinds.
    pub(in crate::route_search) fn is_deck(
        &self,
        point: [f32; 2],
        level: i32,
    ) -> Result<bool, Unsupported> {
        let Some(layer) = self.layer()? else {
            return Ok(false);
        };
        visit(point, level, |cell, _| {
            // A tile centre needs all four sectors, unlike a fountain probe.
            let product = cell_product(&layer, self.levels, cell, false, &mut |p| self.kind(p))
                .map_err(|_| Unsupported)?;
            match product {
                None => Ok(false),
                Some(product) => Ok(!matches!(
                    self.kind(product).map_err(|_| Unsupported)?,
                    Some(3 | 5 | 6)
                )),
            }
        })
    }

    /// Fountain foundation on the sectors covered by the point.
    pub(crate) fn fountain(&self, point: [f32; 2], level: i32) -> Result<bool, Unsupported> {
        let Some(layer) = self.layer()? else {
            return Ok(false);
        };
        fountain_at(&layer, self.levels, point, level, &mut |product| {
            self.kind(product)
        })
        .map_err(|_| Unsupported)
    }

    /// A whole kind-six foundation at the point or across an edge or vertex.
    pub(crate) fn raised_water(
        &self,
        point: [f32; 2],
        level: i32,
        mut shape: impl FnMut([i32; 2], u8) -> Result<bool, Unsupported>,
    ) -> Result<bool, Unsupported> {
        if level < self.levels[0] || level > self.levels[1] {
            return Ok(false);
        }
        visit(point, level, |cell, _| {
            // Vertex neighbours are enumerated on the level above the deck.
            if cell.mask.count_ones() == 2 && level == self.levels[1] {
                return Ok(false);
            }
            let tile = [i32::from(cell.x), i32::from(cell.z)];
            Ok(self.material(tile, level)? == Some(6) && shape(tile, cell.mask)?)
        })
    }
}

/// A cell of the deck foundation layer with a mask of its sectors
/// (`1 << k` for sector `k`), as TS3W keeps it in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FoundationCell {
    pub(crate) x: i8,
    pub(crate) z: i8,
    pub(crate) level: i8,
    pub(crate) mask: u8,
}

/// Test the sectors touched at the point, asking the foundation catalog
/// only for cells with a product.
pub(crate) fn fountain_at(
    layer: &DeckFoundationLayer<'_>,
    levels: [i32; 2],
    point: [f32; 2],
    level: i32,
    kind: &mut dyn FnMut(i32) -> Result<Option<u32>>,
) -> Result<bool> {
    visit(point, level, |cell, any| {
        Ok(cell_kind(layer, levels, cell, any, kind)?
            == Some(oh_formats::catalog_foundation::FOUNTAIN))
    })
}

/// A vertex touches four tiles, an edge two, all other points just one.
fn visit<E>(
    [x, z]: [f32; 2],
    level: i32,
    mut check: impl FnMut(FoundationCell, bool) -> Result<bool, E>,
) -> Result<bool, E> {
    const EPSILON: f32 = 1.0 / 65536.0;
    let near = |value: f32| (-value).max(value) <= EPSILON;
    let byte = |value: f32| value.round_ties_even() as i32 as u8 as i8;
    let level = level as u8 as i8;
    let [floor_x, floor_z] = [x.floor(), z.floor()];
    let [fraction_x, fraction_z] = [x - floor_x, z - floor_z];
    match (near(fraction_x), near(fraction_z)) {
        (true, true) => {
            let [vx, vz] = [byte(x), byte(z)];
            for (dx, dz, mask) in [(-1, -1, 6), (0, -1, 3), (0, 0, 9), (-1, 0, 12)] {
                let cell = FoundationCell {
                    x: vx.wrapping_add(dx),
                    z: vz.wrapping_add(dz),
                    level,
                    mask,
                };
                if check(cell, false)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        (on_x, _) if on_x || near(fraction_z) => {
            let half_up = |value: f32| (f64::from(value) + 0.5).floor() as f32;
            // The tile edge through the point, from its lower end.
            let (start, end) = if on_x {
                let [ex, ez] = [half_up(x), floor_z];
                ([ex, ez], [ex, ez + 1.0])
            } else {
                let [ex, ez] = [floor_x, half_up(z)];
                ([ex, ez], [ex + 1.0, ez])
            };
            let start = start.map(byte);
            let end = end.map(byte);
            for (a, b) in [(start, end), (end, start)] {
                if check(edge_side(a, b, level), false)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        _ => {
            let tile = [floor_x, floor_z].map(|value| value as i32 as u8 as i8);
            if near(fraction_x - 0.5) && near(fraction_z - 0.5) {
                let cell = FoundationCell {
                    x: tile[0],
                    z: tile[1],
                    level,
                    mask: 0xF,
                };
                return check(cell, true);
            }
            let cell = FoundationCell {
                x: tile[0],
                z: tile[1],
                level,
                mask: sector_mask([fraction_x, fraction_z]),
            };
            check(cell, false)
        }
    }
}

/// Sector containing a point, using fractional tile coordinates.
pub(crate) fn sector_mask([x, z]: [f32; 2]) -> u8 {
    match (x > z, 1.0 - x > z) {
        (true, true) => 1,
        (true, false) => 2,
        (false, false) => 4,
        (false, true) => 8,
    }
}

/// The tile sector left of a unit edge from `a` to `b`.
fn edge_side([x0, z0]: [i8; 2], [x1, z1]: [i8; 2], level: i8) -> FoundationCell {
    let [x0, z0, x1, z1] = [x0, z0, x1, z1].map(i32::from);
    let ([x, z], sector) = if x0 == x1 {
        if z1 > z0 {
            ([x0 - 1, z0], 1)
        } else {
            ([x0, z1], 3)
        }
    } else if x1 > x0 {
        ([x0, z0], 0)
    } else {
        ([x1, z0 - 1], 2)
    };
    FoundationCell {
        x: x as u8 as i8,
        z: z as u8 as i8,
        level,
        mask: 1 << sector,
    }
}

pub(crate) fn cell_kind(
    layer: &DeckFoundationLayer<'_>,
    levels: [i32; 2],
    cell: FoundationCell,
    any: bool,
    kind: &mut dyn FnMut(i32) -> Result<Option<u32>>,
) -> Result<Option<u32>> {
    match cell_product(layer, levels, cell, any, kind)? {
        Some(product) => kind(product),
        None => Ok(None),
    }
}

/// In "any" mode a conflict keeps the product found so far. Otherwise an
/// empty or incompatible sector disqualifies the whole cell.
fn cell_product(
    layer: &lot::floors::DeckFoundationLayer<'_>,
    [lowest, highest]: [i32; 2],
    cell: FoundationCell,
    any: bool,
    kind: &mut dyn FnMut(i32) -> Result<Option<u32>>,
) -> Result<Option<i32>> {
    let level = i32::from(cell.level);
    if !(lowest..=highest).contains(&level) {
        return Ok(None);
    }
    let Some(products) = layer.products(
        [i32::from(cell.x), i32::from(cell.z)],
        u32::try_from(level - lowest)?,
    ) else {
        return Ok(None);
    };
    let mut found = -1;
    for (sector, &product) in products.iter().enumerate() {
        if cell.mask & (1 << sector) == 0 {
            continue;
        }
        if product == -1 && !any {
            return Ok(None);
        }
        if found != -1 {
            let same = found == product
                || (product != -1 && {
                    let [a, b] = [kind(found)?, kind(product)?];
                    a.is_some() && a == b
                });
            if !same {
                if any {
                    break;
                }
                return Ok(None);
            }
        }
        found = product;
    }
    Ok((found != -1).then_some(found))
}
