//! Only the special flat-roof finish and the attic wall product belong
//! to the roof tool. Ordinary floors and full walls can share that level.

use super::{key, saved_resource, Replacements};
use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{
    catalog_wall,
    lot::{self, floors},
    types,
};
use std::collections::{BTreeMap, BTreeSet};

mod protection;

pub(super) fn companions(
    package: &Package,
    id: u64,
    roof: &lot::Roof,
    changes: &mut Replacements,
) -> Result<()> {
    let Some(keys) = saved_resource(package, key(id, types::LOT_KEYS))? else {
        return Ok(());
    };
    let table = lot::parse_key_table(&keys)?;
    flat_roofs(package, id, &table, changes)?;
    if !roof.pieces.is_empty() {
        gables(package, id, &table, roof, changes)?;
    }
    Ok(())
}

fn flat_roofs(
    package: &Package,
    id: u64,
    keys: &lot::KeyTable<'_>,
    changes: &mut Replacements,
) -> Result<()> {
    let product = oh_world::lot_roof::flat_finish_key();
    if !keys.keys.values().any(|&k| k == product) {
        return Ok(());
    }
    let palette_key = Tgi {
        type_id: 0x0553_ead4,
        group: 0x0093_d9d1,
        instance: id,
    };
    let Some(bytes) = saved_resource(package, palette_key)? else {
        return Ok(());
    };
    let mut palette = bytes.into_owned();
    let entries = lot::parse_floor_finish_palette(&palette)?;
    let mut use_counts = entries
        .into_iter()
        .filter(|(index, record)| {
            *index != 0 && keys.keys.get(&record.key_ordinals[0]) == Some(&product)
        })
        .map(|(index, record)| (index, record.use_count))
        .collect::<BTreeMap<_, _>>();
    if use_counts.is_empty() {
        return Ok(());
    }
    let pattern_key = floors::floor_pattern_key(id);
    let mask_key = floors::floor_mask_key(id);
    let Some(patterns) = saved_resource(package, pattern_key)? else {
        return Ok(());
    };
    let mut patterns = patterns.into_owned();
    let mut masks = saved_resource(package, mask_key)?
        .context("missing roof floor masks")?
        .into_owned();
    let description = saved_resource(package, key(id, types::LDES))?.context("missing roof lot")?;
    let desc = lot::parse_description(&description)?;
    let [width, depth, layers] = floors::FloorMask::parse(&masks)?.dimensions();
    let grid = floors::PatternLayer::parse(&patterns)?;
    let [nx, nz, n] = grid.dimensions();
    ensure!(
        ([width, depth] == [nx - 1, nz - 1] || [width, depth] == [nx, nz])
            && layers == n
            && [width, depth] == desc.dimensions,
        "inconsistent roof floor sizes"
    );
    let mut cells = Vec::new();
    let start = desc.level_range[0].saturating_neg().max(0) as u32;
    for layer in start..layers {
        let level = desc.level_range[0]
            .checked_add(i32::try_from(layer)?)
            .filter(|&l| l <= desc.level_range[1])
            .context("invalid roof floor level")?;
        for x in 0..width {
            for z in 0..depth {
                let records = grid
                    .tile([x, z], layer)
                    .context("invalid roof floor cell")?;
                let mut sectors = 0;
                for (sector, index) in records.into_iter().enumerate() {
                    if use_counts.contains_key(&index) {
                        sectors |= 1 << sector;
                    }
                }
                if sectors != 0 {
                    cells.push(protection::Cell {
                        tile: [i32::try_from(x)?, i32::try_from(z)?],
                        level,
                        sectors,
                    });
                }
            }
        }
    }
    protection::filter(package, id, &desc, &mut cells)?;
    if !cells.is_empty() {
        for cell in cells {
            let layer = (cell.level - desc.level_range[0]) as usize;
            let [x, z] = cell.tile.map(|v| v as usize);
            let mask = &mut masks[16 + (layer * width as usize + x) * depth as usize + z];
            let offset = 16 + ((layer * nx as usize + x) * nz as usize + z) * 8;
            for (sector, part) in patterns[offset..offset + 8].chunks_exact_mut(2).enumerate() {
                if cell.sectors & (1 << sector) != 0 {
                    let index = u16::from_le_bytes([part[0], part[1]]);
                    let count = use_counts.get_mut(&index).context("missing roof finish")?;
                    part.fill(0);
                    *mask &= !(1 << sector);
                    *count = count.saturating_sub(1);
                }
            }
        }
        // v4 floor palette: 24-byte header then four ordinals, index and count.
        for record in palette[24..].chunks_exact_mut(16) {
            let index = u16::from_le_bytes([record[8], record[9]]);
            if let Some(count) = use_counts.get(&index) {
                record[12..].copy_from_slice(&count.to_le_bytes());
            }
        }
        changes.extend([
            (palette_key, palette),
            (pattern_key, patterns),
            (mask_key, masks),
        ]);
    }
    Ok(())
}

/// A saved lot can hold several graph projections. Match edges in the
/// auxiliary graphs by both endpoint positions and level rather than
/// assuming the IDs coincide. Ignore foundation and pool graphs.
fn gables(
    package: &Package,
    id: u64,
    keys: &lot::KeyTable<'_>,
    roof: &lot::Roof,
    changes: &mut Replacements,
) -> Result<()> {
    let graph_key = Tgi {
        type_id: types::LOT_WALL,
        group: crate::save_handles::WALL_QUERY_GRAPH_GROUP,
        instance: id,
    };
    let sides = Tgi {
        type_id: types::LOT_WALL_ATTRIBUTES,
        group: 0x002f_dacf,
        instance: id,
    };
    let Some(data) = saved_resource(package, graph_key)? else {
        return Ok(());
    };
    let Some(attrs) = saved_resource(package, sides)? else {
        return Ok(());
    };
    let graph = lot::parse_walls(&data)?;
    let attributes = lot::parse_wall_edge_attributes(&attrs)?;
    let mut products = BTreeMap::new();
    let mut selected = BTreeSet::new();
    for edge in &graph.edges {
        let Some(item) = attributes
            .get(&edge.id)
            .and_then(|a| keys.keys.get(&a.metadata))
            .filter(|k| k.type_id == catalog_wall::TYPE)
        else {
            continue;
        };
        let level = graph.vertices[&edge.vertices[0]].floor;
        if !roof.pieces.iter().any(|p| p.floors[0] == level) {
            continue;
        }
        let attic = match products.entry(*item) {
            std::collections::btree_map::Entry::Occupied(entry) => *entry.get(),
            std::collections::btree_map::Entry::Vacant(slot) => {
                let bytes = match saved_resource(package, *item)? {
                    Some(data) => Some(data),
                    None => crate::object_factory::saved_or_catalog(*item)?,
                };
                let is_attic = bytes
                    .as_deref()
                    .map(catalog_wall::parse)
                    .transpose()?
                    .is_some_and(|wall| wall.kind == 2);
                *slot.insert(is_attic)
            }
        };
        if attic {
            selected.insert(edge.id);
        }
    }
    if selected.is_empty() {
        return Ok(());
    }
    let shapes = super::shapes(package, id, roof)?;
    let size = graph.grid_size.map(|n| (n - 1) as f32);
    let mut endpoints = BTreeSet::new();
    let positions = |walls: &lot::Walls, edge: &lot::WallEdge| {
        let mut points = edge.vertices.map(|index| {
            let vertex = &walls.vertices[&index];
            (vertex.floor, vertex.position.map(f32::to_bits))
        });
        points.sort_unstable();
        points
    };
    for edge in graph.edges.iter().filter(|e| selected.contains(&e.id)) {
        let [a, b] = edge.vertices.map(|v| &graph.vertices[&v]);
        if roof.pieces.iter().zip(&shapes).any(|(piece, &shape)| {
            a.floor == b.floor
                && piece.floors[0] == a.floor
                && [a, b]
                    .iter()
                    .all(|v| crate::roof_volumes::outline::contains(shape, size, v.position, true))
        }) {
            endpoints.insert(positions(&graph, edge));
        }
    }
    if endpoints.is_empty() {
        return Ok(());
    }
    let mut removed = BTreeSet::new();
    for group in [0x002e_7b1a, 0x002e_7b1c, 0x002e_7b1d, graph_key.group] {
        let tgi = Tgi { group, ..graph_key };
        let Some(bytes) = saved_resource(package, tgi)? else {
            continue;
        };
        let view = lot::parse_walls(&bytes)?;
        let ids = view
            .edges
            .iter()
            .filter(|edge| {
                (group != graph_key.group || selected.contains(&edge.id))
                    && endpoints.contains(&positions(&view, edge))
            })
            .map(|e| e.id)
            .collect::<BTreeSet<_>>();
        if ids.is_empty() {
            continue;
        }
        let offset = bytes.len() - view.edges.len() * 20;
        changes.push((tgi, discard(&bytes, offset, 20, &ids)?));
        if group == graph_key.group {
            removed = ids;
        }
    }
    for group in [sides.group, 0x004b_faab] {
        let tgi = Tgi { group, ..sides };
        let Some(bytes) = saved_resource(package, tgi)? else {
            continue;
        };
        let table = lot::parse_wall_edge_attributes(&bytes)?;
        if removed.iter().any(|id| table.contains_key(id)) {
            changes.push((tgi, discard(&bytes, 8, 10, &removed)?));
        }
    }
    Ok(())
}

/// Keep all vertex IDs, labels and finish allocations stable. Only the
/// trailing counted table of fixed-width records changes.
fn discard(bytes: &[u8], offset: usize, stride: usize, ids: &BTreeSet<u32>) -> Result<Vec<u8>> {
    let mut output = bytes[..offset].to_vec();
    for row in bytes[offset..].chunks_exact(stride) {
        let id = u32::from_le_bytes(row[..4].try_into()?);
        if !ids.contains(&id) {
            output.extend_from_slice(row);
        }
    }
    let count = u32::try_from((output.len() - offset) / stride)?;
    output[offset - 4..offset].copy_from_slice(&count.to_le_bytes());
    Ok(output)
}
