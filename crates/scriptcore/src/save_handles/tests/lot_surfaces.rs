use super::{lot_surface, terrain, terrain_description};
use anyhow::Result;
use oh_dbpf::{Package, PackageWriter, Tgi};
use oh_formats::{
    lot::{floors, pools},
    types,
};

const ID: u64 = 0x77;
// The tile is (1, 1). Points are ordered by sector bits 1, 2, 4, 8.
const POINTS: [[f32; 2]; 4] = [[1.5, 1.25], [1.75, 1.5], [1.5, 1.75], [1.25, 1.5]];

#[derive(Default)]
struct Surface {
    ground: Option<[i32; 4]>,
    basement: Option<[i32; 4]>,
    arc: Option<i32>,
    water: Option<[f32; 4]>,
    patterns: [u16; 4],
    mask: u8,
}

fn words(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|value| value.to_le_bytes()).collect()
}

impl Surface {
    fn package(&self) -> Result<Package> {
        let mut writer = PackageWriter::new();
        let key = Tgi {
            type_id: types::LDES,
            group: 0,
            instance: ID,
        };
        writer.add(key, &terrain_description([-1, 0]), false)?;
        let mut deck = words(&[1, 2, 2, 2]);
        for layer in [self.basement, self.ground] {
            deck.extend([0xff; 48]);
            deck.extend(
                layer
                    .unwrap_or([-1; 4])
                    .into_iter()
                    .flat_map(i32::to_le_bytes),
            );
        }
        writer.add(floors::deck_foundation_key(ID), &deck, false)?;
        if let Some(level) = self.arc {
            let mut arc = words(&[1, 1, 0, 0, level as u32, 2, 2, 0]);
            arc.extend([0, 0, 1]);
            writer.add(pools::resource_key(ID), &arc, false)?;
        }
        if let Some([a, b, c, d]) = self.water {
            let mut water = words(&[1, 3, 3]);
            water.extend(
                [0., 0., 0., 0., a, c, 0., b, d]
                    .into_iter()
                    .flat_map(f32::to_le_bytes),
            );
            writer.add(floors::terrain_grid_key(ID), &water, false)?;
            let mut heights = words(&[1, 3, 3, 2]);
            heights.extend([-3_f32; 9].into_iter().flat_map(f32::to_le_bytes));
            heights.extend([0; 36]);
            writer.add(floors::height_grid_key(ID), &heights, false)?;
        }
        let mut patterns = words(&[1, 3, 3, 2]);
        patterns.extend([0; 13 * 8]);
        patterns.extend(self.patterns.into_iter().flat_map(u16::to_le_bytes));
        patterns.extend([0; 4 * 8]);
        writer.add(floors::floor_pattern_key(ID), &patterns, false)?;
        let mut mask = words(&[1, 2, 2, 2]);
        mask.extend([0; 7]);
        mask.push(self.mask);
        writer.add(floors::floor_mask_key(ID), &mask, false)?;
        Ok(Package::from_bytes(writer.finish()?)?)
    }
}

fn catalog(product: i32) -> Result<Option<u32>> {
    Ok(match product {
        21 | 22 => Some(3),
        31 => Some(6),
        41 => Some(5),
        51 => Some(2),
        -1 => panic!("an empty sector has no catalog entry"),
        _ => None,
    })
}

/// Every lot of these tests is also asked through streams that are kept.
fn classes(lot: &Package) -> [i32; 4] {
    let once = POINTS.map(|point| lot_surface(lot, ID, point, &mut catalog).unwrap());
    #[cfg(native_stubs)]
    {
        let kept = crate::save_handles::streams::KeptStreams::new(lot);
        for _ in 0..2 {
            let again = POINTS.map(|point| lot_surface(&kept, ID, point, &mut catalog).unwrap());
            assert_eq!(again, once);
        }
    }
    once
}

#[cfg(native_stubs)]
#[test]
fn kept_streams_unpack_each_resource_once_and_repeat_errors() -> Result<()> {
    use crate::save_handles::streams::{KeptStreams, LotStreams};
    use std::rc::Rc;
    let mut writer = PackageWriter::new();
    let [packed, missing] = [1, 2].map(floors::height_grid_key);
    writer.add(packed, &[7; 4096], true)?;
    let package = Package::from_bytes(writer.finish()?)?;
    let kept = KeptStreams::new(&package);
    let [first, second] = [kept.resource(packed)?, kept.resource(packed)?];
    assert!(Rc::ptr_eq(&first, &second));
    assert_eq!(**first, **package.resource(packed)?);
    let [first, second] = [kept.stream(packed)?, kept.stream(packed)?].map(Option::unwrap);
    assert!(Rc::ptr_eq(&first, &second));
    for _ in 0..2 {
        assert!(kept.resource(missing).is_err());
        assert!(kept.stream(missing)?.is_none());
    }
    Ok(())
}

#[test]
fn both_pool_levels_accept_compatible_products_and_require_every_sector() -> Result<()> {
    for products in [[21; 4], [21, 22, 22, 21], [31; 4]] {
        for (ground, basement) in [(Some(products), None), (None, Some(products))] {
            let lot = Surface {
                ground,
                basement,
                water: Some([1.; 4]),
                ..Default::default()
            }
            .package()?;
            assert_eq!(classes(&lot), [terrain::LOT_POOL; 4]);
        }
    }
    for products in [
        [21, 21, -1, 21],
        [21, 21, 31, 21],
        [41; 4],
        [51; 4],
        [99; 4],
    ] {
        let lot = Surface {
            ground: Some(products),
            ..Default::default()
        }
        .package()?;
        assert_eq!(classes(&lot), [terrain::LOT; 4], "{products:?}");
    }
    Ok(())
}

#[test]
fn a_curved_edge_filters_only_its_foundation_level_before_the_next_pool_test() -> Result<()> {
    for base in [0, -1] {
        let mut data = Surface {
            ground: (base == 0).then_some([21; 4]),
            basement: (base == -1).then_some([31; 4]),
            arc: Some(base),
            water: Some([1.; 4]),
            ..Default::default()
        };
        assert_eq!(classes(&data.package()?), [0x40, 0x80, 0x80, 0x40]);
        data.ground = Some([21; 4]);
        data.basement = Some([31; 4]);
        assert_eq!(classes(&data.package()?), [terrain::LOT_POOL; 4]);
    }
    Ok(())
}

#[test]
fn water_must_be_above_both_edge_vertices_and_beats_the_laid_floor() -> Result<()> {
    for (wet, side) in [
        ([1., 1., 0., 0.], 0),
        ([0., 1., 0., 1.], 1),
        ([0., 0., 1., 1.], 2),
        ([1., 0., 1., 0.], 3),
    ] {
        let lot = Surface {
            water: Some(wet),
            patterns: [19; 4],
            mask: 15,
            ..Default::default()
        }
        .package()?;
        let mut expected = [terrain::LOT_FLOOR; 4];
        expected[side] = terrain::LOT_POND;
        assert_eq!(classes(&lot), expected);
    }
    Ok(())
}

#[test]
fn pattern_and_mask_must_cover_the_same_sector_even_on_boundaries() -> Result<()> {
    let lot = Surface {
        patterns: [0, 17, 17, 0],
        mask: 0xf5,
        ..Default::default()
    }
    .package()?;
    assert_eq!(classes(&lot), [0x10, 0x10, 0x20, 0x10]);
    assert_eq!(
        lot_surface(&lot, ID, [1.5, 1.5], &mut catalog)?,
        terrain::LOT_FLOOR
    );
    assert_eq!(
        lot_surface(&lot, ID, [1.25, 1.25], &mut catalog)?,
        terrain::LOT
    );
    let edge = Surface {
        patterns: [1; 4],
        mask: 8,
        ..Default::default()
    }
    .package()?;
    // The sector is chosen before the coordinate at the far edge is clamped.
    assert_eq!(
        lot_surface(&edge, ID, [2., 1.25], &mut catalog)?,
        terrain::LOT_FLOOR
    );
    assert_eq!(
        lot_surface(&edge, ID, [1.25, 2.], &mut catalog)?,
        terrain::LOT
    );
    Ok(())
}
