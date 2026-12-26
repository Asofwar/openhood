//! Lot foundations used by both routing and terrain queries.

use std::{borrow::Cow, collections::HashMap, sync::Mutex};

use anyhow::{ensure, Context, Result};
use oh_dbpf::Package;
use oh_formats::lot::{self, floors::DeckFoundationLayer};

use crate::route_plan::Unsupported;

#[cfg(test)]
pub(crate) mod tests;

/// The mounted catalog is immutable. Resolve its first default pool by
/// full instance, then retain the low 32 bits stored in the sector records.
#[cfg(native_stubs)]
fn legacy_pool() -> Result<Option<i32>> {
    use std::sync::OnceLock;

    use oh_formats::catalog_foundation as catalog;

    static PRODUCT: OnceLock<Option<i32>> = OnceLock::new();
    if let Some(&product) = PRODUCT.get() {
        return Ok(product);
    }
    let vfs = crate::resources::player_vfs()?;
    let mut entries: Vec<_> = vfs.iter_type(catalog::TYPE).collect();
    entries.sort_by_key(|entry| entry.tgi().instance);
    let mut product = None;
    for entry in entries {
        if catalog::is_legacy_pool(&vfs.read(&entry)?)? {
            product = Some(entry.tgi().instance as i32);
            break;
        }
    }
    Ok(*PRODUCT.get_or_init(|| product))
}

/// Brings the grid to one layer for each level. An older lot counts the layers
/// from ground, even when its other grids already include basements, until an
/// edit writes the grid that this returns.
pub(crate) fn deck_bytes(
    bytes: Cow<'_, [u8]>,
    size: [u32; 2],
    levels: [i32; 2],
    version: u16,
) -> Result<Cow<'_, [u8]>> {
    #[cfg(not(native_stubs))]
    let legacy_pool = || anyhow::bail!("foundation catalog unavailable");
    align(bytes, size, levels, version, legacy_pool)
}

fn align(
    bytes: Cow<'_, [u8]>,
    size: [u32; 2],
    [low, high]: [i32; 2],
    version: u16,
    pool: impl FnOnce() -> Result<Option<i32>>,
) -> Result<Cow<'_, [u8]>> {
    const HEADER: usize = 16;
    let [width, depth, stored] = DeckFoundationLayer::parse(&bytes)?.dimensions();
    ensure!([width, depth] == size, "deck footprint does not match LDES");
    let count = u32::try_from(i64::from(high) - i64::from(low) + 1)?;
    // A grid from ground has no layers for the basements.
    if stored == count {
        return Ok(bytes);
    }
    ensure!(version < 40, "deck foundation layer does not match LDES");
    ensure!(
        (i32::from(i8::MIN)..=0).contains(&low)
            && (0..=i32::from(i8::MAX)).contains(&high)
            && stored > high as u32,
        "incomplete legacy deck"
    );
    let stride = (bytes.len() - HEADER) / stored as usize;
    let retained = HEADER + (high as usize + 1) * stride;
    let mut data = bytes.into_owned();
    data.truncate(retained);
    if low < 0 {
        let shift = stride
            .checked_mul(low.unsigned_abs() as usize)
            .context("oversized deck")?;
        let end = retained.checked_add(shift).context("oversized deck")?;
        data.try_reserve_exact(shift)?;
        data.resize(end, 0xff);
        data.copy_within(HEADER..retained, HEADER + shift);
        let (below, upper) = data.split_at_mut(HEADER + shift);
        below[HEADER..].fill(0xff);
        if let Some(product) = pool()? {
            // Move just the matching sectors from ground to signed level -1.
            let basement = &mut below[HEADER + shift - stride..];
            for (src, dst) in upper[..stride]
                .chunks_exact_mut(4)
                .zip(basement.chunks_exact_mut(4))
            {
                if src == product.to_le_bytes() {
                    dst.copy_from_slice(src);
                    src.fill(0xff);
                }
            }
        }
    }
    data[12..HEADER].copy_from_slice(&count.to_le_bytes());
    Ok(Cow::Owned(data))
}

#[cfg(test)]
thread_local! {
    /// Product kinds for tests whose lots are read without a catalog.
    pub(crate) static TEST_KINDS: std::cell::RefCell<HashMap<i32, u32>> = Default::default();
}

/// The lot's optional grid and its resolved catalog products. Absent and
/// unreadable resources have different semantics.
pub(crate) struct Deck {
    bytes: Result<Option<Vec<u8>>, Unsupported>,
    levels: [i32; 2],
    products: Mutex<HashMap<i32, Option<u32>>>,
}

impl Deck {
    pub(crate) fn read(
        package: &Package,
        id: u64,
        size: [u32; 2],
        levels: [i32; 2],
        version: u16,
    ) -> Self {
        let key = lot::floors::deck_foundation_key(id);
        let bytes = package
            .entries()
            .iter()
            .find(|entry| entry.tgi == key)
            .map(|entry| {
                let bytes = package.read(entry).map_err(|_| Unsupported)?;
                deck_bytes(bytes, size, levels, version)
                    .map(Cow::into_owned)
                    .map_err(|_| Unsupported)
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
        #[cfg(test)]
        if let Some(kind) = TEST_KINDS.with(|kinds| kinds.borrow().get(&product).copied()) {
            return Ok(Some(kind));
        }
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

    /// A single sector suffices for the lot-wide construction query.
    #[cfg(native_stubs)]
    pub(crate) fn has_foundation(&self) -> Result<bool, Unsupported> {
        let Some(grid) = self.layer()? else {
            return Ok(false);
        };
        let [width, depth, levels] = grid.dimensions();
        for layer in 0..levels {
            for x in 0..width {
                for z in 0..depth {
                    let products = grid
                        .products([x as i32, z as i32], layer)
                        .ok_or(Unsupported)?;
                    for product in products {
                        if product != -1
                            && matches!(
                                self.kind(product).map_err(|_| Unsupported)?,
                                Some(1 | 2 | 7..=9)
                            )
                        {
                            return Ok(true);
                        }
                    }
                }
            }
        }
        Ok(false)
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

    /// A placed sector still reserves its floor when the catalog product
    /// is unavailable. This query reads the saved product ID directly.
    #[cfg(native_stubs)]
    pub(crate) fn occupied_sectors(&self, tile: [i32; 2], level: i32) -> Result<u8, Unsupported> {
        let Some(layer) = self.layer()? else {
            return Ok(0);
        };
        if level < self.levels[0] || level > self.levels[1] {
            return Ok(0);
        }
        let products = layer
            .products(tile, (level - self.levels[0]) as u32)
            .ok_or(Unsupported)?;
        let mut mask = 0;
        for (sector, product) in products.into_iter().enumerate() {
            if product != -1 {
                mask |= 1 << sector;
            }
        }
        Ok(mask)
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
