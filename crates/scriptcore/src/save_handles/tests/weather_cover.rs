//! Which quarter tiles of a lot rain, snow and falling leaves reach.

use super::{puddle_lot_fixture, PuddleLot};
use crate::rain_puddles::{admissible_parts, Drained, Noise, Part, PuddleLot as _};
use oh_dbpf::{Package, PackageWriter, Tgi};
use oh_formats::types;

const ID: u64 = 0x77;
const SIDE: u32 = 12;
const LEVELS: u32 = 4;

/// Catalog kind, start, end and level of one roof. Kind 0 has no product.
type Piece = (u32, [f32; 2], [f32; 2], i32);

fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn key(type_id: u32, instance: u64) -> Tgi {
    Tgi {
        type_id,
        group: 0,
        instance,
    }
}

/// Floors cover every tile of `floors`; all of the lot is outdoors.
fn lot(pieces: &[Piece], floors: &[u32]) -> PuddleLot {
    let mut writer = PackageWriter::new();
    let mut keys = vec![3, 0, 0];
    keys.extend(words(&[pieces.len() as u32]));
    let mut roof = words(&[5, 0, 0.5_f32.to_bits(), 0, 0]);
    roof.push(1);
    roof.extend(words(&[pieces.len() as u32]));
    for (index, &(kind, start, end, level)) in pieces.iter().enumerate() {
        let ordinal = index as u16 + 1;
        let style_type = if kind == 0 { 0 } else { types::ROOF_STYLE };
        keys.extend(words(&[style_type, 0, u32::from(ordinal), 0]));
        keys.extend(ordinal.to_le_bytes());
        let style = words(&[2, 24, 0, kind, 0, 0, 0.5_f32.to_bits(), 0]);
        writer
            .add(key(types::ROOF_STYLE, u64::from(ordinal)), &style, false)
            .unwrap();
        let [level, x, z, u, v] = [
            level as u32,
            start[0].to_bits(),
            start[1].to_bits(),
            end[0].to_bits(),
            end[1].to_bits(),
        ];
        roof.extend(words(&[u32::from(ordinal), x, z, level, u, v, level]));
        roof.extend(ordinal.to_le_bytes());
        roof.extend(0.5_f32.to_le_bytes());
    }
    writer.add(key(types::LOT_KEYS, ID), &keys, false).unwrap();
    writer.add(key(types::LOT_ROOF, ID), &roof, false).unwrap();
    // An installed game has the gable product. An unreadable one hides it.
    writer
        .add(key(types::ROOF_STYLE, GABLE), &[0], false)
        .unwrap();
    let package = Package::from_bytes(writer.finish().unwrap()).unwrap();

    let cells = (SIDE * SIDE) as usize;
    let mut mask = words(&[1, SIDE, SIDE, LEVELS]);
    let mut patterns = mask.clone();
    let mut rooms = mask.clone();
    for level in 0..LEVELS {
        let floor = floors.contains(&level);
        mask.extend(vec![if floor { 15 } else { 0 }; cells]);
        patterns.extend([u8::from(floor), 0].repeat(cells * 4));
        rooms.extend(vec![0; cells * 8]);
    }
    puddle_lot_fixture(package, ID, [SIDE; 2], LEVELS, [mask, patterns, rooms])
}

fn part(tile: [i32; 2], sector: u8, level: i32) -> Part {
    Part {
        level,
        tile,
        sector,
    }
}

/// Snow and puddles share one answer.
fn open(lot: &PuddleLot, part: Part) -> bool {
    let snow = lot.snow_open(part);
    assert_eq!(lot.open_to_sky(part), snow, "{part:?}");
    snow
}

#[test]
fn a_roof_of_every_kind_keeps_snow_puddles_and_leaves_off_a_floor() {
    for kind in (1..=14).chain(17..=30) {
        // A diagonal roof is stored by two opposite corners of its diamond.
        let diagonal = matches!(kind, 10..=14 | 17 | 23..=26 | 28);
        let [start, end] = if diagonal {
            [[2., 6.], [10., 6.]]
        } else {
            [[2., 2.], [10., 10.]]
        };
        let lot = lot(&[(kind, start, end, 1)], &[0]);
        let under = part([6, 6], 1, 0);
        assert!(!open(&lot, under), "kind {kind}");
        assert!(!lot.uncovered_for_leaves(under), "kind {kind}");
        let beside = part(if diagonal { [2, 2] } else { [0, 0] }, 1, 0);
        assert!(open(&lot, beside), "kind {kind}");
        assert!(lot.uncovered_for_leaves(beside), "kind {kind}");
    }
}

#[test]
fn a_roof_without_a_product_leaves_the_others_standing() {
    let lot = lot(
        &[(0, [0., 0.], [4., 4.], 1), (5, [6., 6.], [10., 10.], 1)],
        &[0],
    );
    assert!(open(&lot, part([1, 1], 1, 0)));
    let under = part([7, 7], 1, 0);
    assert!(!open(&lot, under));
    assert!(!lot.uncovered_for_leaves(under));
}

/// The package of `source` with more resources.
fn with(source: &Package, extra: &[(Tgi, Vec<u8>)]) -> Package {
    let mut writer = PackageWriter::new();
    let replaced = |tgi: Tgi| extra.iter().any(|(key, _)| *key == tgi);
    for entry in source.entries().iter().filter(|e| !replaced(e.tgi)) {
        writer
            .add(entry.tgi, &source.read(entry).unwrap(), false)
            .unwrap();
    }
    for (tgi, bytes) in extra {
        writer.add(*tgi, bytes, false).unwrap();
    }
    Package::from_bytes(writer.finish().unwrap()).unwrap()
}

fn product(name: u64, kind: u32) -> (Tgi, Vec<u8>) {
    let style = words(&[2, 24, 0, kind, 0, 0, 0.5_f32.to_bits(), 0]);
    (key(types::ROOF_STYLE, name), style)
}

const GABLE: u64 = 0xA4A4_0594_A5F2_C200;
const TALL_GABLE: u64 = 0x4B83_05A7_9BEB_6C2F;
const TALL_GABLE_MOUNTAIN: u64 = 0x170B_2198_8761_354E;

#[test]
fn a_roof_without_a_product_is_built_as_a_gable() {
    let mut lot = lot(&[(0, [2., 2.], [10., 10.], 1)], &[0]);
    lot.package = with(&lot.package, &[product(GABLE, 1)]).into();
    let under = part([6, 6], 1, 0);
    assert!(!open(&lot, under));
    assert!(!lot.uncovered_for_leaves(under));
    assert!(open(&lot, part([0, 0], 1, 0)));
}

/// The shipped products hold neither name, so odd kinds tell them apart.
#[test]
fn the_former_tall_gable_name_resolves_to_the_present_one() {
    let mut lot = lot(&[(5, [2., 2.], [10., 10.], 1)], &[0, 2]);
    let mut keys = vec![3, 0, 0];
    keys.extend(words(&[1, types::ROOF_STYLE, 0]));
    keys.extend(TALL_GABLE_MOUNTAIN.to_le_bytes());
    keys.extend(1_u16.to_le_bytes());
    let deck = part([6, 6], 1, 2);
    for (tall, plain, shelters) in [(5, 6, true), (6, 5, false)] {
        lot.package = with(
            &lot.package,
            &[
                (key(types::LOT_KEYS, ID), keys.clone()),
                product(TALL_GABLE, tall),
                product(GABLE, plain),
            ],
        )
        .into();
        lot.roofs = Default::default();
        assert_eq!(open(&lot, deck), !shelters);
    }
}

#[test]
fn a_position_under_a_roof_without_a_product_is_not_outside() -> anyhow::Result<()> {
    use crate::route_search::world_lot::tests::lot_package;
    use oh_formats::lot::{floors, rooms};

    // Two by two tiles, two levels, 5 m above the world's zero.
    let base = lot_package(0., [0, 0]);
    let roofs = lot(&[(0, [0., 0.], [1., 2.], 1)], &[]).package;
    let mut rooms = words(&[1, 2, 2, 2]);
    rooms.extend([0; 64]);
    let mut terrain = words(&[1, 3, 3]);
    terrain.extend([0; 36]);
    let mut extra = vec![
        (rooms::resource_key(ID), rooms.clone()),
        (rooms::upper_scan_key(ID), rooms),
        (floors::terrain_grid_key(ID), terrain),
    ];
    for entry in roofs.entries() {
        extra.push((entry.tgi, roofs.read(entry)?.into_owned()));
    }
    let outside = |package: &std::sync::Arc<Package>, x: f32| {
        super::super::position_is_outside_on_lot(package, ID, [x, 8., 0.5])
    };
    // Nothing can be built without the gable product.
    let bare = std::sync::Arc::new(with(&base, &extra));
    assert!(outside(&bare, 0.5)?);
    let gable = std::sync::Arc::new(with(&bare, &[product(GABLE, 1)]));
    assert!(!outside(&gable, 0.5)?);
    assert!(outside(&gable, 1.5)?);

    // A lot is read once, and again from the package an edit of it mounts.
    let mut kept = super::super::OutsideLots::default();
    let mut ask = |package, x: f32| {
        let outside = kept.is_outside(package, ID, [x, 8., 0.5])?;
        let resources = kept.lots[&ID].resources.borrow();
        let terrain = resources[&floors::terrain_grid_key(ID)].as_ptr();
        anyhow::Ok((outside, terrain))
    };
    let (outside, terrain) = ask(&bare, 0.5)?;
    assert!(outside);
    assert_eq!(ask(&bare, 1.5)?, (true, terrain));
    assert!(!ask(&gable, 0.5)?.0);
    assert!(ask(&bare, 0.5)?.0);
    Ok(())
}

#[test]
fn each_roof_failure_of_a_lot_is_named_once() {
    let named = |id: u64| {
        let failures = crate::roof_volumes::FAILURES.lock().unwrap();
        failures.iter().filter(|(lot, _)| *lot == id).count()
    };
    let ask = |id: u64, roof: Option<&[u8]>| {
        let mut lot = lot(&[(0, [0., 0.], [4., 4.], 1)], &[0]);
        lot.lot_id = id;
        let mut writer = PackageWriter::new();
        for entry in lot.package.entries() {
            let bytes = lot.package.read(entry).unwrap();
            let bytes = match roof {
                Some(bad) if entry.tgi.type_id == types::LOT_ROOF => bad,
                _ => &bytes,
            };
            let mut tgi = entry.tgi;
            if tgi.instance == ID {
                tgi.instance = id;
            }
            writer.add(tgi, bytes, false).unwrap();
        }
        lot.package = Package::from_bytes(writer.finish().unwrap())
            .unwrap()
            .into();
        assert!(open(&lot, part([1, 1], 1, 0)));
    };
    let id = 0x5EED_0000_0000_0123;
    ask(id, None);
    ask(id, None);
    assert_eq!(named(id), 1);
    // The table itself becomes unreadable later.
    ask(id, Some(&[5]));
    ask(id, Some(&[5]));
    assert_eq!(named(id), 2);
    assert_eq!(named(id + 1), 0);
}

#[test]
fn bare_ground_under_a_roof_stays_open_but_catches_no_leaves() {
    let lot = lot(&[(5, [2., 2.], [10., 10.], 1)], &[]);
    let under = part([6, 6], 1, 0);
    assert!(open(&lot, under));
    assert!(!lot.uncovered_for_leaves(under));
}

#[test]
fn a_floor_above_shelters_a_floor_but_not_bare_ground() {
    let ground = part([6, 6], 1, 0);
    for (floors, dry) in [(&[1][..], false), (&[0, 1], true), (&[0], false)] {
        let lot = lot(&[], floors);
        assert_eq!(open(&lot, ground), !dry, "{floors:?}");
        assert_eq!(lot.uncovered_for_leaves(ground), !floors.contains(&1));
    }
}

#[test]
fn only_leaves_stop_at_the_eaves_of_a_higher_roof() {
    // The centre of this quarter lies 0.17 m outside the walls.
    let eave = part([1, 6], 2, 0);
    let above = lot(&[(5, [2., 2.], [10., 10.], 1)], &[0]);
    assert!(open(&above, eave));
    assert!(!above.uncovered_for_leaves(eave));
    let same = lot(&[(5, [2., 2.], [10., 10.], 0)], &[0]);
    assert!(open(&same, eave));
    assert!(same.uncovered_for_leaves(eave));
}

#[test]
fn a_roof_dries_the_whole_puddle_around_it() {
    let noise = Noise::new(1, vec![255]).unwrap();
    let count = |pieces: &[Piece]| {
        let mut lot = lot(pieces, &[0]);
        lot.heights = words(&[1, SIDE + 1, SIDE + 1, LEVELS]);
        for level in 0..LEVELS {
            let height = (level as f32 * 3.).to_le_bytes();
            let vertices = (SIDE + 1) * (SIDE + 1);
            lot.heights.extend(height.repeat(vertices as usize));
        }
        admissible_parts(&lot, &noise, &Drained::new(&lot, &noise)).len()
    };
    assert_eq!(count(&[]), (SIDE * SIDE * 4) as usize);
    // One wet surface covers the lot and reaches under the roof.
    assert_eq!(count(&[(5, [4., 4.], [6., 6.], 1)]), 0);
}

/// The original marks the columns under full roofs once for all levels.
/// Half gables, half hips and mansards count from their own level down.
#[test]
fn a_full_roof_shelters_a_floor_above_it_and_a_partial_one_does_not() {
    let deck = part([6, 6], 1, 2);
    for (kind, shelters) in [(1, true), (5, true), (20, true), (3, false), (6, false)] {
        let lot = lot(&[(kind, [2., 2.], [10., 10.], 1)], &[0, 2]);
        assert_eq!(open(&lot, deck), !shelters, "kind {kind}");
        assert!(lot.uncovered_for_leaves(deck), "kind {kind}");
    }
    // Too small for a flat top, a mansard is built as a hipped roof.
    for (size, shelters) in [(8., false), (6., true)] {
        let lot = lot(&[(4, [3., 3.], [3. + size, 3. + size], 1)], &[0, 2]);
        assert_eq!(open(&lot, deck), !shelters, "size {size}");
    }
}

/// Pools are foundation kind 3, fountains kind 6.
#[test]
fn a_roof_does_not_shelter_the_floor_of_a_pool_or_fountain() {
    use crate::route_search::height::foundation::TEST_KINDS;

    let mut deck = words(&[1, SIDE, SIDE, LEVELS]);
    let cells = (SIDE * SIDE * LEVELS) as usize;
    // Tile (6, 6) of level 0.
    let tile = (6 * SIDE + 6) as usize;
    for cell in 0..cells {
        let product = if cell == tile { 7_i32 } else { -1 };
        deck.extend(product.to_le_bytes().repeat(4));
    }
    let deck_key = oh_formats::lot::floors::deck_foundation_key(ID);
    for (kind, dry) in [(3, false), (6, false), (2, true)] {
        TEST_KINDS.with(|kinds| kinds.borrow_mut().insert(7, kind));
        let mut lot = lot(&[(5, [2., 2.], [10., 10.], 1)], &[0]);
        lot.package = with(&lot.package, &[(deck_key, deck.clone())]).into();
        assert_eq!(open(&lot, part([6, 6], 1, 0)), !dry, "kind {kind}");
        assert!(!open(&lot, part([7, 6], 1, 0)), "kind {kind}");
    }
    TEST_KINDS.with(|kinds| kinds.borrow_mut().remove(&7));
}

/// The circle around the greenhouse reaches 23 m from the middle of the
/// quarter, strictly.
#[test]
fn no_puddle_gathers_around_a_greenhouse() {
    let mut lot = lot(&[], &[0]);
    // The middle of the west quarter of tile (6, 6) lies at x = 6 1/6.
    let west = part([6, 6], 8, 0);
    let [x, z] = crate::rain_puddles::part_centre(west.tile, west.sector);
    for (distance, open) in [(22.9, false), (23.1, true)] {
        lot.set_greenhouse(Some([x - distance, 40., z]));
        assert_eq!(lot.open_to_sky(west), open, "{distance}");
        assert!(lot.snow_open(west));
    }
    lot.set_greenhouse(None);
    assert!(lot.open_to_sky(west));
}

#[test]
fn a_round_roof_shelters_an_octagon_of_whole_tiles() {
    // The rim is a circle of 6 m around (6, 6). The octagon is 11 tiles
    // wide around the middle of tile (6, 6) and cuts 3 tiles at a corner.
    let lot = lot(&[(8, [2., 2.], [10., 10.], 1)], &[0]);
    for (tile, sector, dry) in [
        ([1, 6], 8, true),
        ([11, 6], 2, true),
        ([0, 6], 2, false),
        ([2, 2], 1, false),
        ([3, 3], 1, true),
    ] {
        assert_eq!(open(&lot, part(tile, sector, 0)), !dry, "{tile:?}");
    }
    assert!(!lot.uncovered_for_leaves(part([0, 6], 2, 0)));
}
