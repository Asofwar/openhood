use super::*;
use oh_formats::{catalog_wall, lot::floors};

const PALETTE: Tgi = Tgi {
    type_id: 0x0553_ead4,
    group: 0x0093_d9d1,
    instance: ID,
};
const GRAPH: Tgi = Tgi {
    type_id: types::LOT_WALL,
    group: crate::save_handles::WALL_QUERY_GRAPH_GROUP,
    instance: ID,
};
const PROJECTION: Tgi = Tgi {
    group: 0x002e_7b1c,
    ..GRAPH
};
const SIDES: Tgi = Tgi {
    type_id: types::LOT_WALL_ATTRIBUTES,
    group: 0x002f_dacf,
    instance: ID,
};

fn wall(kind: u32) -> Vec<u8> {
    let mut bytes = words(&[1, 2, 1]);
    bytes.extend([0; 33]);
    bytes.extend(words(&[kind, 0, 0, 0, 0, 0, 0, 0]));
    bytes
}

fn graph(base: u32) -> Vec<u8> {
    let mut bytes = words(&[1, 0, 3, 3, 0, 0, 0, 5]);
    for (id, x, z) in [
        (1, 1_f32, 0_f32),
        (2, 2., 0.),
        (3, 2., 1.),
        (4, 0., 0.),
        (5, 0., 1.),
    ] {
        bytes.extend(words(&[id, x.to_bits(), z.to_bits(), 1]));
    }
    bytes.extend(words(&[1, 0, 3]));
    for (id, a, b) in [(1, 1, 2), (2, 2, 3), (3, 4, 5)] {
        bytes.extend(words(&[id + base, a, 0, b, 0]));
    }
    bytes
}

fn mixed_lot() -> Result<Package> {
    let source = package(5)?;
    let mut data = PackageWriter::new();
    let attic = key(31, catalog_wall::TYPE);
    let plain = key(32, catalog_wall::TYPE);
    for entry in source.entries() {
        let mut bytes = source.read(entry)?.into_owned();
        if entry.tgi == key(ID, types::LOT_KEYS) {
            bytes[3..7].copy_from_slice(&6_u32.to_le_bytes());
            let tail = bytes.split_off(bytes.len() - 4);
            for (index, item) in [
                (4_u16, attic),
                (5, plain),
                (6, oh_world::lot_roof::flat_finish_key()),
                (7, key(7, 7)),
            ] {
                bytes.extend(managed_key_bytes(Some(item)));
                bytes.extend(index.to_le_bytes());
            }
            bytes.extend(tail);
        } else if entry.tgi == floors::floor_pattern_key(ID) {
            // One exposed roof sector, an ordinary finish, and another
            // roof sector reserved by a deck on that level.
            bytes[48..56].copy_from_slice(&[1, 0, 2, 0, 1, 0, 0, 0]);
        } else if entry.tgi == floors::floor_mask_key(ID) {
            bytes[20] = 0x87;
        }
        data.add(entry.tgi, &bytes, false)?;
    }
    let mut deck = words(&[1, 2, 2, 2]);
    deck.extend((0..32).flat_map(|i| (if i == 18 { 99_i32 } else { -1 }).to_le_bytes()));
    data.add(floors::deck_foundation_key(ID), &deck, false)?;
    let palette = words(&[4, 0, 0, 0, 0, 2, 6, 0, 1, 2, 7, 0, 2, 1]);
    data.add(PALETTE, &palette, false)?;
    data.add(attic, &wall(2), false)?;
    data.add(plain, &wall(1), false)?;
    data.add(GRAPH, &graph(0), false)?;
    data.add(PROJECTION, &graph(50), false)?;
    let mut attrs = words(&[4, 3]);
    for (id, kind) in [(1_u32, 4_u16), (2, 5), (3, 4)] {
        attrs.extend(id.to_le_bytes());
        attrs.extend(kind.to_le_bytes());
        attrs.extend([0; 4]);
    }
    data.add(SIDES, &attrs, false)?;
    Ok(Package::from_bytes(data.finish()?)?)
}

#[test]
fn removing_a_roof_preserves_other_finishes_decks_and_unrelated_walls() -> Result<()> {
    with_package(mixed_lot()?, |original| {
        edit::remove_all(ID);
        let current = active_package()?.unwrap();
        assert!(read(&current, ID)?.unwrap().pieces.is_empty());
        let get = |k| saved_resource(&current, k).map(|v| v.unwrap().into_owned());
        let patterns = get(floors::floor_pattern_key(ID))?;
        assert_eq!(
            floors::PatternLayer::parse(&patterns)?.tile([0, 0], 1),
            Some([0, 2, 1, 0])
        );
        assert_eq!(get(floors::floor_mask_key(ID))?[20], 0x86);
        let palette = lot::parse_floor_finish_palette(&get(PALETTE)?)?;
        assert_eq!((palette[&1].use_count, palette[&2].use_count), (1, 1));
        assert_eq!(
            saved_resource(original, floors::floor_mask_key(ID))?.unwrap()[20],
            0x87
        );
        for (resource, expected) in [(GRAPH, [2, 3]), (PROJECTION, [52, 53])] {
            let walls = lot::parse_walls(&get(resource)?)?;
            assert_eq!(walls.vertices.len(), 5);
            assert_eq!(
                walls.edges.iter().map(|e| e.id).collect::<Vec<_>>(),
                expected
            );
        }
        let attrs = lot::parse_wall_edge_attributes(&get(SIDES)?)?;
        assert_eq!(attrs.keys().copied().collect::<Vec<_>>(), [2, 3]);
        assert_eq!(erased_at([1, 0, 0]) & 0x07, 1);
        Ok(())
    })
}

/// The sectors of a flat roof tile that are gone.
fn erased_at(tile: [u32; 3]) -> u8 {
    let mut curve = 0;
    let ids = [];
    let mut rises = [];
    let tiles = [tile];
    let mut erased = [0];
    let target = crate::lot_focus::RoofBuffersV1 {
        count: 0,
        ids: ids.as_ptr(),
        rises: rises.as_mut_ptr(),
        curve: &mut curve,
        floor_count: 1,
        floor_tiles: tiles.as_ptr(),
        erased: erased.as_mut_ptr(),
    };
    // SAFETY: only the curve and one live tile are requested.
    #[allow(unsafe_code)]
    let revision = unsafe { oh_copy_roof_rises_v1(ID, 0, &target) };
    assert!((1..u64::MAX).contains(&revision));
    erased[0]
}

/// While a pool is dragged the scene has a level that the lot has yet to get.
#[test]
fn a_flat_roof_is_found_over_the_level_of_a_shown_pool() -> Result<()> {
    use crate::saved_native_reader::tool_edit::preview;
    with_package(mixed_lot()?, |_| {
        edit::remove_all(ID);
        let current = active_package()?.unwrap();
        let key = floors::floor_pattern_key(ID);
        let mut patterns = saved_resource(&current, key)?.unwrap().into_owned();
        let layers = u32::from_le_bytes(patterns[12..16].try_into()?);
        let plane = (patterns.len() - 16) / layers as usize;
        patterns[12..16].copy_from_slice(&(layers + 1).to_le_bytes());
        patterns.splice(16..16, vec![0; plane]);
        let edited = current.with_overlay([(key, Some(patterns))])?;
        preview::show_package(ID, &current, edited, 1);
        let shown = std::panic::catch_unwind(|| erased_at([2, 0, 0]));
        preview::clear();
        assert_eq!(shown.expect("the roof under the preview") & 0x07, 1);
        assert_eq!(erased_at([1, 0, 0]) & 0x07, 1);
        Ok(())
    })
}
