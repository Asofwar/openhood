use oh_dbpf::{Package, PackageWriter};
use oh_formats::lot::floors;
use oh_world::native_objects::NativeObjects;

use crate::route_plan::Unsupported;
use crate::route_search::{
    candidate::CandidateWorld, filter::FilterWorld, world::SavedSearchWorld,
    world_lot::tests::lot_package,
};

pub(crate) fn package(cell: [i32; 4], layer: i32, water: f32) -> Package {
    let mut writer = PackageWriter::new();
    let base = lot_package(0., [99, 0]);
    for entry in base.entries() {
        writer
            .add(entry.tgi, &base.read(entry).unwrap(), false)
            .unwrap();
    }
    let mut grid = [1_i32, 2, 2, 2]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect::<Vec<_>>();
    for index in 0..8 {
        let products = if index == layer * 4 { cell } else { [-1; 4] };
        grid.extend(products.into_iter().flat_map(i32::to_le_bytes));
    }
    writer
        .add(floors::deck_foundation_key(0x77), &grid, false)
        .unwrap();
    let mut surface = [1_i32, 3, 3]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect::<Vec<_>>();
    surface.extend([water; 9].into_iter().flat_map(f32::to_le_bytes));
    writer
        .add(floors::terrain_grid_key(0x77), &surface, false)
        .unwrap();
    Package::from_bytes(writer.finish().unwrap()).unwrap()
}

pub(crate) fn mounted<'a>(
    objects: &'a NativeObjects,
    package: &'a Package,
    sea: Option<f32>,
) -> SavedSearchWorld<'a> {
    let world = SavedSearchWorld::new(objects, package, [0x77], sea, &|_, _| None).unwrap();
    world.lots[0].deck.products.lock().unwrap().extend([
        (9, Some(1)),
        (10, Some(1)),
        (11, Some(3)),
        (12, Some(3)),
        (15, Some(5)),
        (16, Some(6)),
        (17, None),
    ]);
    world
}

#[test]
fn a_submerged_plan_from_point_uses_the_regular_level_rule_over_a_pool() {
    let objects = NativeObjects::from_saved([]).unwrap();
    let package = package([11; 4], 0, 0.);
    let mut world = mounted(&objects, &package, None);
    let lot = &mut std::sync::Arc::get_mut(&mut world.lots).unwrap()[0];
    lot.submerged = true;
    assert_eq!(lot.nearest_level(lot.local([0.5, 7., 0.5]), true), Ok(1));
    assert_eq!(lot.nearest_level(lot.local([1.5, 7., 1.5]), false), Ok(0));
}

#[test]
fn deck_points_require_compatible_sectors_even_at_tile_centres() {
    let objects = NativeObjects::from_saved([]).unwrap();
    for (cell, expected) in [
        ([9, 10, 9, 10], true),
        ([9, 10, 9, -1], false),
        ([9, 11, 9, 10], false),
        ([11; 4], false),
        ([15; 4], false),
        ([16; 4], false),
        ([17; 4], true),
        ([-1; 4], false),
    ] {
        let package = package(cell, 0, 0.);
        let world = mounted(&objects, &package, None);
        let lot = &world.lots[0];
        assert_eq!(lot.is_deck([0.5, 0.5], 0), Ok(expected), "{cell:?}");
        assert_eq!(lot.is_deck([0.5, 0.5], 1), Ok(false));
    }
}

#[test]
fn deck_points_check_both_sides_of_edges_and_all_corners_of_a_vertex() {
    let objects = NativeObjects::from_saved([]).unwrap();
    let package = package([-1, 9, 10, -1], 1, 0.);
    let world = mounted(&objects, &package, None);
    let lot = &world.lots[0];
    for point in [[1., 1.], [1., 0.25], [0.5, 1.], [0.75, 0.5], [0.5, 0.75]] {
        assert_eq!(lot.is_deck(point, 1), Ok(true), "{point:?}");
    }
    for point in [
        [0., 0.],
        [1., 0.],
        [0., 1.],
        [0.1, 0.5],
        [0.5, 0.5],
        [f32::NAN, 0.],
        [0., f32::INFINITY],
        [-255., -255.],
        [257., 257.],
    ] {
        assert_eq!(lot.is_deck(point, 1), Ok(false), "{point:?}");
    }
    assert_eq!(lot.is_deck([1., 1.], 257), Ok(false));
}

#[test]
fn compatible_pool_products_cover_the_floor_even_with_a_higher_sea() {
    let objects = NativeObjects::from_saved([]).unwrap();
    let world_package = package([11, 12, 11, 12], 0, 0.);
    let world = mounted(&objects, &world_package, Some(23.));
    let view = &world.lots[0];
    assert_eq!(view.foundation_kind([0, 0], 0), Ok(Some(3)));
    assert_eq!(view.point_in_pool([0.5, 5., 0.5]), Ok(true));
    assert_eq!(view.point_in_pool([0.5, 8., 0.5]), Ok(false));
    // Just under the next floor a path in the pool keeps the pool's level.
    let high = [0.5, 7.9, 0.5];
    assert_eq!(view.nearest_level(view.local(high), true), Ok(1));
    assert_eq!(world.level_of_curve(high), Ok(0));
    assert_eq!(world.ground_height(0.5, 0.5), Ok(7.75));
    assert_eq!(world.ground_height(1., 0.5), Ok(23.));
    assert_eq!(world.terrain_height(0.5, 0.5, 0), Ok(5.));
    for cell in [[11, 12, 11, -1], [11, 12, 16, 12], [17; 4]] {
        let world_package = package(cell, 0, 0.);
        let world = mounted(&objects, &world_package, None);
        assert_eq!(world.ground_height(0.5, 0.5), Ok(5.));
    }
}

#[test]
fn kind_six_checks_adjoining_cells_but_requires_an_upper_layer_at_vertices() {
    let objects = NativeObjects::from_saved([]).unwrap();
    let world_package = package([16; 4], 0, 0.);
    let world = mounted(&objects, &world_package, Some(20.));
    assert_eq!(world.ground_height(0.5, 0.5), Ok(7.75));
    assert_eq!(world.ground_height(1., 0.5), Ok(5.75));
    assert_eq!(world.ground_height(1., 1.), Ok(5.75));
    assert_eq!(world.ground_height(1.1, 0.5), Ok(20.));
    let upper_package = package([16; 4], 1, 0.);
    let upper = mounted(&objects, &upper_package, None);
    assert_eq!(upper.surface_height_at(1., 1., 1, false, false), Ok(8.));
}

#[test]
fn a_fountain_lifts_only_covered_sectors_and_replaces_lot_water() {
    let objects = NativeObjects::from_saved([]).unwrap();
    let world_package = package([15, -1, -1, -1], 0, 1.5);
    let world = mounted(&objects, &world_package, None);
    assert_eq!(world.ground_height(0.5, 0.25), Ok(5.1875));
    let wet = |point| {
        world
            .surface_sample(point, 0, false, false, true)
            .unwrap()
            .water
    };
    assert!(!wet([0.5, 0.25]));
    assert!(wet([0.75, 0.5]));
    assert_eq!(world.ground_height(0.5, 0.5), Ok(5.1875));
    assert_eq!(world.ground_height(0.75, 0.5), Ok(6.5));
    assert_eq!(world.terrain_height(0.75, 0.5, 0), Ok(5.));
    assert_eq!(world.terrain_height(0.5, 0.25, 0), Ok(5.1875));
    assert_eq!(world.terrain_height(0.5, 0.25, 1), Ok(8.));
    // A distant lot is not in the point's bucket, even if byte coordinates wrap.
    assert_eq!(
        world.floor_height_at(256.5, 0.25, 0, false),
        Err(Unsupported)
    );
    let flooded_package = package([15; 4], 0, 1.5);
    let flooded = mounted(&objects, &flooded_package, Some(9.));
    assert_eq!(flooded.ground_height(0.5, 0.5), Ok(9.));
}

#[test]
fn malformed_deck_does_not_mean_an_empty_lot() {
    let mut writer = PackageWriter::new();
    writer
        .add(floors::deck_foundation_key(1), &[0; 12], false)
        .unwrap();
    let package = Package::from_bytes(writer.finish().unwrap()).unwrap();
    let deck = super::Deck::read(&package, 1, [2, 2], [0, 1], 40);
    assert_eq!(deck.material([0, 0], 0), Err(Unsupported));
}

#[test]
fn legacy_grids_start_at_ground_and_only_default_pool_sectors_move_down() {
    let raw: Vec<_> = [1_i32, 1, 1, 3, 17, 44, -1, 17, 17, 22, 33, 44, 9, 9, 9, 9]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    let aligned = super::align((&raw[..]).into(), [1, 1], [-2, 1], 39, || Ok(Some(17))).unwrap();
    let view = floors::DeckFoundationLayer::parse(&aligned).unwrap();
    assert_eq!(view.dimensions(), [1, 1, 4]);
    assert_eq!(view.products([0, 0], 0), Some([-1; 4]));
    assert_eq!(view.products([0, 0], 1), Some([17, -1, -1, 17]));
    assert_eq!(view.products([0, 0], 2), Some([-1, 44, -1, -1]));
    assert_eq!(view.products([0, 0], 3), Some([17, 22, 33, 44]));
    assert_eq!(view.products([0, 0], 4), None);
    let missing = super::align((&raw[..]).into(), [1, 1], [-1, 2], 32, || Ok(None)).unwrap();
    let view = floors::DeckFoundationLayer::parse(&missing).unwrap();
    assert_eq!(view.products([0, 0], 0), Some([-1; 4]));
    assert_eq!(view.products([0, 0], 1), Some([17, 44, -1, 17]));
}

#[test]
fn modern_and_inconsistent_decks_do_not_request_a_legacy_pool() {
    let raw: Vec<_> = [1_i32, 1, 1, 1, 17, 44, -1, 17]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    let align = |size, levels, version| {
        super::align((&raw[..]).into(), size, levels, version, || {
            panic!("unexpected catalog lookup")
        })
    };
    assert!(align([1, 1], [-1, 0], 40).is_err());
    assert!(align([1, 1], [-1, 1], 39).is_err());
    assert!(align([2, 1], [-1, 0], 39).is_err());
    assert!(align([1, 1], [i32::MIN, 0], 39).is_err());
    assert_eq!(align([1, 1], [0, 0], 40).unwrap(), raw);
    assert_eq!(align([1, 1], [0, 0], 39).unwrap(), raw);
    // An edited lot keeps its old description and has all its layers.
    let edited = [&[1_i32, 1, 1, 2][..], &[17; 4], &[17; 4]].concat();
    let edited: Vec<_> = edited.into_iter().flat_map(i32::to_le_bytes).collect();
    let kept = super::align((&edited[..]).into(), [1, 1], [-1, 0], 39, || {
        panic!("unexpected catalog lookup")
    });
    assert_eq!(kept.unwrap(), edited);
}
