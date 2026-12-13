//! Surface flags on a lot after the world water tests.

use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{
    lot::{self, floors},
    types,
};

use super::read_lot_resource;
use crate::route_search::{
    height::foundation::{cell_kind, sector_mask, FoundationCell},
    world_lot::LotView,
};

pub(crate) const LOT: i32 = 0x10;
pub(crate) const LOT_FLOOR: i32 = 0x20;
pub(crate) const LOT_POOL: i32 = 0x40;
pub(crate) const LOT_POND: i32 = 0x80;

/// The requested world level only controls the preceding world water checks.
/// The lot itself starts at level zero, clamped to the available levels.
pub(crate) fn lot_surface(
    package: &Package,
    lot_id: u64,
    [x, z]: [f32; 2],
    kind: &mut dyn FnMut(i32) -> Result<Option<u32>>,
) -> Result<i32> {
    let bytes = read_lot_resource(
        package,
        Tgi {
            type_id: types::LDES,
            group: 0,
            instance: lot_id,
        },
    )?;
    let desc = lot::parse_description(&bytes)?;
    let [low, high] = desc.level_range;
    ensure!(
        low <= high && i8::try_from(low).is_ok() && i8::try_from(high).is_ok(),
        "invalid lot level range"
    );
    let level = 0_i32.clamp(low, high);
    let layer = (level - low) as u32;
    let [width, depth] = desc.dimensions;
    let [dx, dz] = [x - desc.origin[0], z - desc.origin[2]];
    let (sin, cos) = f64::from(desc.heading).sin_cos();
    let (sin, cos) = (sin as f32, cos as f32);
    let local = [cos * dx - sin * dz, sin * dx + cos * dz];
    ensure!(local.into_iter().all(f32::is_finite), "invalid lot point");

    // Select the triangle before clamping the signed tile bytes. At the far
    // edge the tile changes, but the sector still belongs to the original point.
    let sector = sector_mask(local.map(|n| n - n.floor()));
    let tile = std::array::from_fn(|i| {
        let byte = local[i].floor() as i32 as i8;
        i32::from(byte).clamp(0, (desc.dimensions[i] - 1).min(i8::MAX as u32) as i32)
    });
    let entry = |key| package.entries().iter().find(|item| item.tgi == key);

    if let Some(deck) = entry(floors::deck_foundation_key(lot_id)) {
        let bytes = package.read(deck)?;
        let grid = floors::DeckFoundationLayer::parse(&bytes)?;
        ensure!(
            grid.dimensions() == [width, depth, (high - low + 1) as u32],
            "deck foundation layer does not match LDES"
        );
        let mut curves = None;
        for base in [level, level - 1] {
            if base < low {
                continue;
            }
            let cell = FoundationCell {
                x: tile[0] as i8,
                z: tile[1] as i8,
                level: base as i8,
                mask: 15,
            };
            if !matches!(
                cell_kind(&grid, desc.level_range, cell, false, kind)?,
                Some(3 | 6)
            ) {
                continue;
            }
            // A pool needs the whole foundation tile, but a curved edge
            // tests the centre and two vertices of just the selected sector.
            if curves.is_none() {
                curves = LotView::read(package, lot_id);
            }
            if curves
                .as_ref()
                .context("missing lot pool data")?
                .pool_shape_at(tile, base, sector)
                .map_err(|_| anyhow::anyhow!("invalid curved pool boundary"))?
            {
                return Ok(LOT_POOL);
            }
        }
    }

    if level == 0 {
        if let Some(water) = entry(floors::terrain_grid_key(lot_id)) {
            let bytes = package.read(water)?;
            let water = floors::TerrainGrid::parse(&bytes)?;
            let bytes = read_lot_resource(package, floors::height_grid_key(lot_id))?;
            let heights = floors::HeightGrid::parse(&bytes)?;
            let [x, z] = tile.map(|v| v as u32);
            let [a, b] = match sector {
                1 => [[x, z], [x + 1, z]],
                2 => [[x + 1, z], [x + 1, z + 1]],
                4 => [[x, z + 1], [x + 1, z + 1]],
                _ => [[x, z], [x, z + 1]],
            };
            let wet = |point| -> Result<bool> {
                let surface = water.vertex(point).context("missing lot water vertex")?;
                let floor = heights
                    .vertex(point, layer)
                    .context("missing lot floor vertex")?;
                Ok(surface > floor)
            };
            if wet(a)? && wet(b)? {
                return Ok(LOT_POND);
            }
        }
    }

    let Some(patterns) = entry(floors::floor_pattern_key(lot_id)) else {
        return Ok(LOT);
    };
    let bytes = package.read(patterns)?;
    let patterns = floors::FloorPatterns::parse(&bytes)?;
    let pattern = patterns
        .pattern(tile, layer, sector.trailing_zeros() as usize)
        .context("missing lot floor pattern sector")?;
    if pattern != 0 {
        let bytes = read_lot_resource(package, floors::floor_mask_key(lot_id))?;
        let mask = floors::FloorMask::parse(&bytes)?;
        if mask
            .sectors(tile, layer)
            .context("missing lot floor mask tile")?
            & sector
            != 0
        {
            return Ok(LOT_FLOOR);
        }
    }
    Ok(LOT)
}
