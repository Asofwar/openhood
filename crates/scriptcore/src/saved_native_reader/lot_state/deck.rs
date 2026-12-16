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
