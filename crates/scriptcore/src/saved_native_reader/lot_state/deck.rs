//! Shared by creation and demolition. The playable deck is inset by one
//! tile on all four sides. Pattern rows have a trailing vertex in each axis.
use oh_dbpf::Tgi;
use oh_formats::{catalog_wall, lot::floors, types};
use std::collections::BTreeMap;

fn finish(name: &[u8], group: u32) -> Tgi {
    Tgi {
        type_id: catalog_wall::FINISH_TYPE,
        group,
        instance: crate::clip_ids::name_hash(name),
    }
}

/// Prefer the expansion's deck. The base material is selected only when the
/// installed catalog cannot supply the houseboat finish.
pub(crate) fn default_floor() -> Option<Tgi> {
    let deck = finish(b"Floor_Houseboat_Default", 18 << 27);
    let planks = finish(b"Floor_wood_Planks", 0);
    [deck, planks]
        .into_iter()
        .find(|key| crate::resources::installed_resource_exists(key) == Some(true))
}

fn table(material: Tgi) -> Vec<u8> {
    let mut out = 3u16.to_le_bytes().to_vec();
    out.push(0);
    let void = Tgi {
        type_id: 0xdead,
        group: 0,
        instance: 0xdead,
    };
    let none = Tgi {
        type_id: 0,
        group: 0,
        instance: 0,
    };
    let keys = [void, none, material];
    out.extend((keys.len() as u32).to_le_bytes());
    for (ordinal, key) in keys.into_iter().enumerate() {
        out.extend(key.type_id.to_le_bytes());
        out.extend(key.group.to_le_bytes());
        out.extend(key.instance.to_le_bytes());
        out.extend((ordinal as u16).to_le_bytes());
    }
    out.extend(0u32.to_le_bytes());
    out
}

fn palette(uses: u32) -> Vec<u8> {
    let mut bytes: Vec<_> = [4u32, 0, 0, 0, 0, 2]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    for (product, index, count) in [(0u16, 1u32, 1), (2, 2, uses)] {
        bytes.extend([product, 1, 1, 1].into_iter().flat_map(u16::to_le_bytes));
        bytes.extend(index.to_le_bytes());
        bytes.extend(count.to_le_bytes());
    }
    bytes
}

fn surface(id: u64, [width, depth]: [u32; 2], material: Tgi) -> BTreeMap<Tgi, Vec<u8>> {
    let key = |type_id, group| Tgi {
        type_id,
        group,
        instance: id,
    };
    let header = |x, z| {
        [1u32, x, z, 1]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>()
    };
    let mut patterns = header(width + 1, depth + 1);
    let mut flags = header(width, depth);
    let mut uses = 0;
    for x in 0..=width {
        for z in 0..=depth {
            let vertex = x == width || z == depth;
            let interior = x > 0 && x + 1 < width && z > 0 && z + 1 < depth;
            let pattern = if vertex || interior {
                uses += 4;
                2u16
            } else {
                0
            };
            patterns.extend([pattern; 4].into_iter().flat_map(u16::to_le_bytes));
            if !vertex {
                flags.push(if interior { 0xff } else { 0xf0 })
            }
        }
    }
    BTreeMap::from([
        (key(types::LOT_KEYS, 0), table(material)),
        (key(0x0553_ead4, 0x0093_d9d1), palette(uses)),
        (floors::floor_pattern_key(id), patterns),
        (floors::floor_mask_key(id), flags),
    ])
}

/// The new key table belongs to this empty deck. Callers retaining older
/// layers must relocate their ordinals before publishing the combined lot.
pub(crate) fn resources(id: u64, dimensions: [u32; 2]) -> BTreeMap<Tgi, Vec<u8>> {
    if dimensions.into_iter().any(|n| !(4..=64).contains(&n)) {
        return BTreeMap::new();
    }
    let Some(material) = default_floor() else {
        return BTreeMap::new();
    };
    surface(id, dimensions, material)
}

/// Append a single unoccupied ground-level routing space. The level length
/// includes the four-byte geometry length, and the geometry starts with its
/// own version. Nothing in the trailer references a removed owner.
pub(super) fn ground_routing(bytes: &mut Vec<u8>) {
    let levels = [1u32, 0, 1, 0, 0, 0, 0];
    let geometry = [11u32, 0];
    let sizes = [4 + 4 * levels.len() as u32, 4 * geometry.len() as u32];
    bytes.extend(
        sizes
            .into_iter()
            .chain(levels)
            .chain(geometry)
            .chain([1, 0])
            .flat_map(u32::to_le_bytes),
    );
}

/// Rebuild the routing sections when clearing a lot, preserving the original
/// frame, main entrance, costs and alternate endpoints of boundary portals.
pub(crate) fn clear_geometry(bytes: &[u8]) -> Option<Vec<u8>> {
    let lot = oh_formats::lot_routing::parse(bytes).ok()?;
    let placement_end = 16usize.checked_add(some_word(bytes, 12)?)?;
    // An installed world keeps the records of its own version. The saved
    // numbers count the records, so those that stay are numbered again.
    let (version, records) = lot.portal_records().ok()?;
    let mut numbers = std::collections::HashMap::new();
    let mut kept = Vec::new();
    for record in records {
        if record.get(4..6) != Some(&0x1205u16.to_le_bytes()[..]) {
            continue;
        }
        let number = u32::try_from(numbers.len() + 1).ok()?;
        numbers.insert(u32::from_le_bytes(*record.first_chunk()?), number);
        kept.extend(number.to_le_bytes());
        kept.extend(&record[4..]);
    }
    let tables = crate::route_search::world_portals::keep_portals(bytes, &numbers);
    let mut output = match tables {
        Some(tables) => tables,
        None => bytes.get(..placement_end)?.to_vec(),
    };
    let placement_end = output.len();
    let size = u32::try_from(placement_end - 16).ok()?;
    output.get_mut(12..16)?.copy_from_slice(&size.to_le_bytes());
    // The front doors went with the building. The lowest level is the ground.
    output.get_mut(44..52)?.fill(0xff);
    output.get_mut(52..56)?.fill(0);
    // Older placements have no terrain mask. A nonzero mask is always the
    // last word of a placement that supports it. No footprint survived.
    if (0..32).any(|level| lot.placement().terrain_footprints_ready(level)) {
        output.last_chunk_mut::<4>()?.fill(0);
    }
    output.extend(version.to_le_bytes());
    output.extend(u32::try_from(numbers.len()).ok()?.to_le_bytes());
    output.extend(kept);
    let length = u32::try_from(output.len() - placement_end).ok()?;
    output
        .get_mut(16..20)?
        .copy_from_slice(&length.to_le_bytes());
    ground_routing(&mut output);
    Some(output)
}

fn some_word(bytes: &[u8], offset: usize) -> Option<usize> {
    Some(u32::from_le_bytes(*bytes.get(offset..)?.first_chunk()?) as usize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_formats::lot;

    #[test]
    fn pattern_padding_is_not_a_playable_tile() -> anyhow::Result<()> {
        let id = 7;
        let material = finish(b"test", 0);
        let layers = surface(id, [5, 8], material);
        let patterns = lot::parse_floor_patterns(&layers[&floors::floor_pattern_key(id)])?;
        assert_eq!(patterns.size, [6, 9]);
        assert_eq!(patterns.sample(0, 1, 1), Some([2; 4]));
        assert_eq!(patterns.sample(0, 4, 2), Some([0; 4]));
        assert_eq!(patterns.sample(0, 5, 2), Some([2; 4]));
        let flags = lot::parse_floor_flags(&layers[&floors::floor_mask_key(id)])?;
        assert_eq!(flags.sample(0, 0, 1), Some(0xf0));
        assert_eq!(flags.sample(0, 1, 1), Some(0xff));
        let get = |type_id, group| {
            &layers[&Tgi {
                type_id,
                group,
                instance: id,
            }]
        };
        let keys = lot::parse_key_table(get(types::LOT_KEYS, 0))?;
        let entries = lot::parse_floor_finish_palette(get(0x0553_ead4, 0x0093_d9d1))?;
        let selected = &entries[&2];
        assert_eq!(selected.use_count, 4 * (3 * 6 + 6 + 8));
        assert_eq!(keys.keys[&selected.key_ordinals[0]], material);
        Ok(())
    }
}
