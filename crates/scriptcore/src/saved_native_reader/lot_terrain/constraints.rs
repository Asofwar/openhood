//! Restrictions on changes to one interior vertex of a saved lot.

use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{
    catalog_wall,
    lot::{
        self,
        floors::{self, FloorMask, FloorPatterns, HeightGrid},
    },
    types,
};

use super::{bytes, objects::Objects};
use crate::{route_search::world_lot::LotView, save_handles::WALL_QUERY_GRAPH_GROUP};

fn cells([x, z]: [u32; 2]) -> [[i32; 2]; 4] {
    let [x, z] = [x as i32, z as i32];
    [[x - 1, z - 1], [x, z - 1], [x, z], [x - 1, z]]
}

fn covered(package: &Package, id: u64, layer: u32, point: [u32; 2]) -> Result<bool> {
    let Some(patterns) = bytes(package, floors::floor_pattern_key(id))? else {
        return Ok(false);
    };
    let patterns = FloorPatterns::parse(&patterns)?;
    let masks = bytes(package, floors::floor_mask_key(id))?;
    let masks = masks.as_deref().map(FloorMask::parse).transpose()?;
    for tile in cells(point) {
        let mut patterned = false;
        for sector in 0..4 {
            patterned |= patterns
                .pattern(tile, layer, sector)
                .context("missing floor pattern")?
                != 0;
        }
        if patterned
            && masks
                .as_ref()
                .and_then(|m| m.sectors(tile, layer))
                .context("missing floor mask")?
                != 0
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn basement(
    package: &Package,
    id: u64,
    grid: &HeightGrid<'_>,
    point: [u32; 2],
    layer: u32,
    height: f32,
) -> Result<bool> {
    let Some(mask) = bytes(package, floors::basement_mask_key(id))? else {
        return Ok(false);
    };
    let mask = FloorMask::parse_basement(&mask)?;
    // Basement layers count downwards from -1. Check every sector facing
    // any of the nine vertices around and including the edited one.
    for below in 0..layer {
        for x in point[0] - 1..=point[0] + 1 {
            for z in point[1] - 1..=point[1] + 1 {
                for (tile, sectors) in cells([x, z]).into_iter().zip([6, 3, 9, 12]) {
                    if mask.sectors(tile, below).is_some_and(|m| m & sectors != 0) {
                        let base = grid
                            .vertex(point, layer - 1 - below)
                            .context("missing basement height")?;
                        return Ok(height < base + 3.);
                    }
                }
            }
        }
    }
    Ok(false)
}

fn wall(
    package: &Package,
    id: u64,
    grid: &HeightGrid<'_>,
    point: [u32; 2],
    layer: u32,
    height: f32,
) -> Result<bool> {
    let key = |type_id, group| Tgi {
        type_id,
        group,
        instance: id,
    };
    let Some(data) = bytes(package, key(types::LOT_WALL, WALL_QUERY_GRAPH_GROUP))? else {
        return Ok(false);
    };
    let graph = lot::parse_walls(&data)?;
    let at = point.map(|n| n as f32);
    let mut touching = graph
        .edges
        .iter()
        .filter_map(|edge| {
            let [a, b] = edge.vertices.map(|index| &graph.vertices[&index]);
            if a.floor != b.floor || !(-1..=0).contains(&a.floor) {
                return None;
            }
            let other = if a.position == at {
                b
            } else if b.position == at {
                a
            } else {
                return None;
            };
            Some((edge.id, other))
        })
        .peekable();
    if touching.peek().is_none() {
        return Ok(false);
    }
    let attributes = bytes(package, key(types::LOT_WALL_ATTRIBUTES, 0x002f_dacf))?
        .context("missing wall attributes")?;
    let attributes = lot::parse_wall_edge_attributes(&attributes)?;
    let keys = bytes(package, key(types::LOT_KEYS, 0))?.context("missing wall keys")?;
    let keys = lot::parse_key_table(&keys)?;
    for (edge, other) in touching {
        let Some(&key) = attributes
            .get(&edge)
            .and_then(|a| keys.keys.get(&a.metadata))
        else {
            continue;
        };
        if key.type_id != catalog_wall::TYPE {
            continue;
        }
        let product = match bytes(package, key)? {
            Some(data) => data,
            None => {
                let vfs = crate::resources::player_vfs()?;
                let entry = vfs.get(&key).context("missing wall product")?;
                vfs.read(&entry)?.into_owned()
            }
        };
        let product = catalog_wall::parse(&product)?;
        if other.floor == 0 {
            if product.flags & 8 != 0 {
                return Ok(true);
            }
            if product.field_8c == 1 {
                let distance = (at[0] - other.position[0]).hypot(at[1] - other.position[1]);
                let other_y = grid
                    .height(other.position, layer)
                    .context("missing wall endpoint height")? as f32;
                if (height - other_y).abs() > distance * 3_f32.sqrt() {
                    return Ok(true);
                }
            }
        } else if product.flags & 16 != 0
            && !matches!(key.instance, catalog_wall::POOL | catalog_wall::FOUNTAIN)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether the edit leaves the vertex where it is. Such an edit is admitted
/// whatever stands there.
fn unchanged(old: f32, height: f32) -> bool {
    (old - height).abs() <= 1. / 65536.
}

pub(super) fn allowed(
    package: &Package,
    id: u64,
    grid: &HeightGrid<'_>,
    point: [u32; 2],
    layer: u32,
    [old, height]: [f32; 2],
    objects: &Objects,
) -> Result<bool> {
    ensure!(old.is_finite(), "invalid saved ground vertex");
    if unchanged(old, height) {
        return Ok(true);
    }
    if !(-30. ..=30.).contains(&height) || covered(package, id, layer, point)? {
        return Ok(false);
    }
    if layer != 0 {
        let lot = LotView::read(package, id).context("missing lot foundation data")?;
        for tile in cells(point) {
            if matches!(
                lot.foundation_kind(tile, -1)
                    .ok()
                    .context("invalid foundation")?,
                Some(3 | 6)
            ) {
                return Ok(false);
            }
        }
        if height < old && basement(package, id, grid, point, layer, height)? {
            return Ok(false);
        }
    }
    // A raised corner may require clearance on successive upper storeys.
    let mut target = height;
    for above in layer + 1..grid.dimensions()[2] {
        target += 0.1875;
        let next = grid
            .vertex(point, above)
            .context("missing floor above vertex")?;
        if target - 0.046875 < next || (target - next).abs() <= 1. / 65536. {
            break;
        }
        if covered(package, id, above, point)? {
            return Ok(false);
        }
    }
    Ok(!wall(package, id, grid, point, layer, height)? && !objects.refuse(point))
}
