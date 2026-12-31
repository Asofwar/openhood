//! Stage related DBPF resources together. Existing snapshots keep their original bytes.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{
    lot::{self, floors, managers, rooms},
    types,
};

use super::{ground::Ground, key, lot_state, resource, Reader};
use crate::{
    saved_native_reader::{lot_terrain::Surface, rooms::build::GRAPHS},
    saved_world_routing::ClearedLot,
};

pub(super) struct Reset {
    pub(super) package: Package,
    pub(super) changed: BTreeSet<Tgi>,
    pub(super) surface: Surface,
    pub(super) routing: Option<ClearedLot>,
}

type Edits = BTreeMap<Tgi, Vec<u8>>;

pub(super) fn words<const N: usize>(values: [u32; N]) -> Vec<u8> {
    values.into_iter().flat_map(u32::to_le_bytes).collect()
}

fn filled<const N: usize>(header: [u32; N], size: usize, value: u8) -> Vec<u8> {
    let mut data = words(header);
    data.resize(data.len() + size, value);
    data
}

pub(super) fn flat_layers(id: u64, [width, depth]: [u32; 2]) -> Edits {
    let tiles = width as usize * depth as usize;
    let vertices = (width + 1) as usize * (depth + 1) as usize;
    let grid = [1, width, depth, 1];
    let lattice = [1, width + 1, depth + 1, 1];
    let mut exterior = 13u16.to_le_bytes().to_vec();
    exterior.extend(1u32.to_le_bytes());
    exterior.extend(0i16.to_le_bytes());
    exterior.extend(0u32.to_le_bytes());
    let mut edits = BTreeMap::from([
        (
            floors::floor_pattern_key(id),
            filled(lattice, vertices * 8, 0),
        ),
        (floors::floor_mask_key(id), filled(grid, tiles, 0xff)),
        (
            floors::deck_foundation_key(id),
            filled(grid, tiles * 16, 0xff),
        ),
        (floors::basement_mask_key(id), words([1, width, depth, 0])),
        (rooms::classification_key(id), exterior),
        (
            key(id, types::LOT_GRID, 0x00a6_d544),
            filled(grid, tiles, 0),
        ),
        (key(id, types::LOT_GRID, 0x00c0_a9f3), words(grid)),
        (
            key(id, 0x060e_1826, 0x000e_3277),
            filled(grid, tiles.div_ceil(8), 0),
        ),
        (
            key(id, 0x05ff_3549, 0x0013_7be1),
            filled([1, width + 1, depth + 1], vertices.div_ceil(8), 0),
        ),
        (
            key(id, 0x05ff_6ba4, 0x0095_8344),
            filled([1, width, depth * 4], tiles * 4, 2),
        ),
    ]);
    for definition in 0..4 {
        edits.insert(
            rooms::definition_key(id, definition),
            filled(grid, tiles * 8, 0),
        );
    }
    for group in GRAPHS {
        // No vertices or edges. The sole remaining label is outside.
        edits.insert(
            key(id, types::LOT_WALL, group),
            words([1, 0, width + 1, depth + 1, 1, 0, 0, 0, 1, 0, 0]),
        );
    }
    edits
}

fn without_roof(mut bytes: Vec<u8>) -> Result<Vec<u8>> {
    let count = lot::parse_roof(&bytes)?.pieces.len();
    // Keep the selected material, curve and optional style. The count and
    // fixed-size pieces are the last fields in all supported versions.
    bytes.truncate(bytes.len() - 34 * count - 4);
    bytes.extend(0u32.to_le_bytes());
    Ok(bytes)
}

fn manager(package: &Package, k: Tgi) -> Result<Option<Vec<u8>>> {
    Ok(Some(match k.type_id {
        types::LOT_ROOF => {
            without_roof(resource(package, k)?.context("missing roof")?.into_owned())?
        }
        types::LOT_TERRAIN_LAYERS => words([14, 0, u32::MAX, 0, 0]),
        types::LOT_WALL_ATTRIBUTES | 0x9133_81f2 => words([4, 0]),
        types::WALL_FLOOR_COMPOSITOR => words([5, 16, 0, 0, 2, 4, 0]),
        lot::MODULAR_STAIRS_TYPE => words([6, 0, 0]),
        managers::POOLS_TYPE => words([7, 0]),
        managers::CHIMNEYS_TYPE
        | managers::PLATFORMS_TYPE
        | managers::RUGS_TYPE
        | 0x0891_32e8
        | 0x0a0c_e7a9
        | 0x0a38_8c4f
        | 0x0dc1_e525 => words([1, 0]),
        0x092e_36ea if k.group == 0x002e_32f3 => words([0]),
        0x092e_36ea if k.group == 0x0081_5518 => words([1, 0]),
        0xf12e_5e12 => words([2, 0, 0, 0, 0, 0]),
        0x0553_ead4 => words([4, 0, 0, 0, 0, 0]),
        _ => return Ok(None),
    }))
}

// Roof materials and other retained settings still refer to the lot key table.
// Translate the new deck palette instead of replacing those ordinals.
fn merge_keys(old: &[u8], fresh: &[u8], palette: &mut [u8]) -> Result<Vec<u8>> {
    let existing = lot::parse_editable_key_table(old)?;
    let deck = lot::parse_key_table(fresh)?;
    lot::parse_floor_finish_palette(palette)?;
    let mut output = old[..old.len() - existing.tail.len()].to_vec();
    let mut next = existing
        .keys
        .last_key_value()
        .map_or(0, |(&id, _)| u32::from(id) + 1);
    let mut count = u32::try_from(existing.keys.len())?;
    let mut indices = BTreeMap::new();
    for (index, key) in deck.keys {
        let ordinal = if let Some((&ordinal, _)) = existing.keys.iter().find(|(_, k)| **k == key) {
            ordinal
        } else {
            let ordinal = u16::try_from(next)?;
            next += 1;
            output.extend(key.type_id.to_le_bytes());
            output.extend(key.group.to_le_bytes());
            output.extend(key.instance.to_le_bytes());
            output.extend(ordinal.to_le_bytes());
            count += 1;
            ordinal
        };
        indices.insert(index, ordinal);
    }
    output[3..7].copy_from_slice(&count.to_le_bytes());
    output.extend(existing.tail);
    for row in palette[24..].chunks_exact_mut(16) {
        for ordinal in row[..8].chunks_exact_mut(2) {
            let id = u16::from_le_bytes([ordinal[0], ordinal[1]]);
            ordinal.copy_from_slice(&indices.get(&id).context("deck palette key")?.to_le_bytes());
        }
    }
    Ok(output)
}

fn deck(package: &Package, id: u64, dimensions: [u32; 2]) -> Result<Edits> {
    let mut data = lot_state::deck::resources(id, dimensions);
    let keys = key(id, types::LOT_KEYS, 0);
    if let Some(existing) = resource(package, keys)? {
        let new_keys = data.remove(&keys).context("deck keys")?;
        let palette = data
            .get_mut(&key(id, 0x0553_ead4, 0x0093_d9d1))
            .context("deck material")?;
        let table = merge_keys(&existing, &new_keys, palette)?;
        data.insert(keys, table);
    }
    ensure!(
        data.contains_key(&floors::floor_pattern_key(id)),
        "unavailable deck finish"
    );
    Ok(data)
}

impl Reset {
    pub(super) fn prepare(
        reader: &Reader,
        package: &Package,
        id: u64,
        description: &[u8],
        desc: &lot::Description<'_>,
        diving: bool,
    ) -> Result<Self> {
        let ground_key = floors::height_grid_key(id);
        let source = resource(package, ground_key)?.context("missing terrain")?;
        let sea = if desc.version >= 58 && desc.tail.get(9).is_some_and(|v| *v != 0) && !diving {
            reader
                .routing
                .as_ref()
                .and_then(|r| r.sea_level)
                .map(|v| v - desc.origin[1])
        } else {
            None
        };
        let ground = Ground::restore(&source, desc.dimensions, desc.level_range, sea)?;
        let surface = Surface::restored(reader, id, &ground.heights, desc.dimensions)?;
        let mut edits = flat_layers(id, desc.dimensions);
        edits.insert(
            key(id, types::LDES, 0),
            ground.description(description, desc)?,
        );
        edits.insert(ground_key, ground.heights);
        edits.insert(floors::terrain_grid_key(id), ground.water);
        let mut removed = Vec::new();
        for entry in package
            .entries()
            .iter()
            .filter(|e| e.has_stream() && e.tgi.instance == id)
        {
            let k = entry.tgi;
            if k.type_id == types::LOT_TERRAIN_PAINT && k.group != 0x00c2_67b3 {
                removed.push(k);
            } else if let Some(bytes) = manager(package, k)? {
                edits.insert(k, bytes);
            }
        }
        if desc.houseboat {
            edits.extend(deck(package, id, desc.dimensions)?);
        }
        let route_key = key(id, types::LOT_LOCATION, 0);
        let routing = if let Some(source) = resource(package, route_key)? {
            let data = lot_state::deck::clear_geometry(&source).context("lot boundary portals")?;
            let routing = ClearedLot::read(id, &data)?;
            edits.insert(route_key, data);
            Some(routing)
        } else {
            None
        };
        let changed = edits.keys().chain(&removed).copied().collect();
        let package = package.with_overlay(
            edits
                .into_iter()
                .map(|(key, bytes)| (key, Some(bytes)))
                .chain(removed.into_iter().map(|key| (key, None))),
        )?;
        Ok(Self {
            package,
            changed,
            surface,
            routing,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restored_managers_agree_on_dimensions_and_the_only_room() -> Result<()> {
        let id = 42;
        let data = flat_layers(id, [4, 9]);
        let rooms = rooms::ExteriorRooms::parse(&data[&rooms::classification_key(id)])?;
        assert!(rooms.contains(0));
        assert!(!rooms.contains(1));
        for definition in 0..4 {
            let grid = rooms::parse(&data[&rooms::definition_key(id, definition)])?;
            assert_eq!(grid.dimensions(), [4, 9, 1]);
            assert_eq!(grid.room([3.5, 8.25], 0), Some(0));
        }
        for group in GRAPHS {
            let graph = lot::parse_walls(&data[&key(id, types::LOT_WALL, group)])?;
            assert_eq!(graph.grid_size, [5, 10]);
            assert!(graph.edges.is_empty());
        }
        let base = floors::FloorMask::parse_basement(&data[&floors::basement_mask_key(id)])?;
        assert_eq!(base.dimensions(), [4, 9, 0]);
        let deck = floors::DeckFoundationLayer::parse(&data[&floors::deck_foundation_key(id)])?;
        assert_eq!(deck.products([3, 8], 0), Some([-1; 4]));
        Ok(())
    }

    #[test]
    fn deck_keys_reuse_existing_ordinals_without_replacing_other_products() -> Result<()> {
        fn table(rows: &[(u16, u64)]) -> Vec<u8> {
            let mut bytes = 3u16.to_le_bytes().to_vec();
            bytes.push(0);
            bytes.extend((rows.len() as u32).to_le_bytes());
            for &(id, instance) in rows {
                bytes.extend(words([123, 0]));
                bytes.extend(instance.to_le_bytes());
                bytes.extend(id.to_le_bytes());
            }
            bytes.extend(0u32.to_le_bytes());
            bytes
        }
        let old = table(&[(3, 17), (7, 32)]);
        let new = table(&[(0, 32), (1, 41)]);
        let mut palette = words([4, 0, 0, 0, 0, 1]);
        palette.extend([1u16, 0, 0, 0].into_iter().flat_map(u16::to_le_bytes));
        palette.extend(words([2, 18]));
        let keys = merge_keys(&old, &new, &mut palette)?;
        let merged = lot::parse_key_table(&keys)?;
        assert_eq!(merged.keys[&3].instance, 17);
        assert_eq!(merged.keys[&8].instance, 41);
        let finishes = lot::parse_floor_finish_palette(&palette)?;
        assert_eq!(finishes[&2].key_ordinals, [8, 7, 7, 7]);
        Ok(())
    }
}
