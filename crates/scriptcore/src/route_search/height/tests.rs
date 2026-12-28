use oh_dbpf::{Package, PackageWriter, Tgi};
use oh_formats::world_pond::{WaterNode, WorldPond};
use oh_formats::{lot, types};
use oh_world::native_objects::NativeObjects;

use crate::route_search::{
    candidate::CandidateWorld, filter::FilterWorld, radial::RadialWorld, world::SavedSearchWorld,
    world_lot::tests::lot_package, SearchWorld,
};

/// Two overlapping lots. The root layer appears before the top-level lot,
/// but its child is registered later and stored last in the package.
fn overlapping_lots() -> Package {
    let mut writer = PackageWriter::new();
    let roots = Tgi {
        type_id: 0x9062_0000,
        group: 1,
        instance: 1,
    };
    let mut list = 2_u32.to_le_bytes().to_vec();
    list.extend(2_u32.to_le_bytes());
    for (id, kind) in [(20_u64, 2_u32), (10, 1)] {
        list.extend(id.to_le_bytes());
        list.extend(kind.to_le_bytes());
    }
    writer.add(roots, &list, false).unwrap();
    let mut layer = vec![4, 0, 1, 0, 0, 0, 65, 0];
    layer.extend(1_u32.to_le_bytes());
    layer.extend(30_u64.to_le_bytes());
    layer.extend(1_u32.to_le_bytes());
    writer
        .add(
            Tgi {
                type_id: 0x03D8_6EA4,
                group: 0,
                instance: 20,
            },
            &layer,
            false,
        )
        .unwrap();
    for (id, height) in [(10, 1.0), (30, 2.0)] {
        let base = lot_package(height, [0; 2]);
        for entry in base.entries() {
            if entry.tgi.type_id == types::LDES || entry.tgi == lot::floors::height_grid_key(0x77) {
                writer
                    .add(
                        Tgi {
                            instance: id,
                            ..entry.tgi
                        },
                        &base.read(entry).unwrap(),
                        false,
                    )
                    .unwrap();
            }
        }
    }
    Package::from_bytes(writer.finish().unwrap()).unwrap()
}

#[test]
fn hierarchy_order_wins_even_over_an_earlier_root_lot() {
    let objects = NativeObjects::from_saved([]).unwrap();
    let package = overlapping_lots();
    let world =
        SavedSearchWorld::new(&objects, &package, [10, 30], None, &|_, _| Some(0.0)).unwrap();
    assert_eq!(world.lot_at(1., 1.), Some(30));
    assert_eq!(world.lot_at(2., 2.), Some(30));
    assert_eq!(world.terrain_height(1., 1., 0), Ok(7.));
    assert_eq!(world.world_failure(), Ok(()));
}

#[test]
fn floor_height_uses_the_requested_layer_and_extrapolates_beyond_both_ends() {
    let objects = NativeObjects::from_saved([]).unwrap();
    let package = lot_package(1., [0, 7]);
    let world = SavedSearchWorld::new(&objects, &package, [0x77], None, &|_, _| Some(4.)).unwrap();
    for (level, expected) in [(-2, 0.), (0, 6.), (1, 8.), (3, 14.)] {
        assert_eq!(world.terrain_height(1., 1., level), Ok(expected));
        assert_eq!(world.routing_height(1., 1., level, true, false), expected);
    }
    assert_eq!(world.ground_height(1., 1.), Ok(6.));
    assert_eq!(world.world_failure(), Ok(()));
}

#[test]
fn plan_from_point_uses_the_floor_mask_then_the_surface_in_world_space() {
    let objects = NativeObjects::from_saved([]).unwrap();
    let package = lot_package(0., [0; 2]);
    let mut world =
        SavedSearchWorld::new(&objects, &package, [0x77], Some(6.), &|_, _| Some(4.)).unwrap();
    world.candidate.sources.ponds = Some(&[]);
    world.candidate.sources.bridge_layer = Some(true);
    world.candidate.sources.bridges =
        Some(&|_, _| Ok(Some([[2., 6., 10.], [10., 9., 10.], [18., 6., 10.]])));
    assert_eq!(
        world.plan_from_point_start([10., -3., 10.]),
        Ok([10., 9., 10.])
    );
    // Tile 0 has a floor on level 1, tile 1 does not. Level 0 lies below sea level.
    assert_eq!(
        world.plan_from_point_start([0.5, 7., 0.5]),
        Ok([0.5, 8., 0.5])
    );
    assert_eq!(
        world.plan_from_point_start([1.5, 7., 1.5]),
        Ok([1.5, 6., 1.5])
    );
    std::sync::Arc::get_mut(&mut world.lots).unwrap()[0].special = true;
    assert_eq!(
        world.plan_from_point_start([1.5, 6., 1.5]),
        Ok([1.5, 5., 1.5])
    );
    assert_eq!(
        world.plan_from_point_start([1.5, 7., 1.5]),
        Ok([1.5, 8., 1.5])
    );
    assert_eq!(world.world_failure(), Ok(()));
}

#[test]
fn spiral_reaches_the_first_sample_beyond_the_square_and_stops() {
    let mut seen = Vec::new();
    assert_eq!(
        super::terrain_spiral(0., 0., |x, z| {
            seen.push([x, z]);
            Ok(-100.)
        }),
        Ok(-100.)
    );
    assert_eq!(seen.len(), 50);
    assert_eq!(
        &seen[..10],
        &[
            [0., 0.],
            [0.02, 0.],
            [0.02, -0.02],
            [0., -0.02],
            [-0.02, -0.02],
            [-0.02, 0.],
            [-0.02, 0.02],
            [0., 0.02],
            [0.02, 0.02],
            [0.04, 0.02],
        ]
    );
    assert_eq!(seen[49], [0.08, 0.06]);
    let mut calls = 0;
    assert_eq!(
        super::terrain_spiral(0., 0., |_, _| {
            calls += 1;
            Ok(if calls == 2 { -99.99998 } else { -99.99999 })
        }),
        Ok(-99.99998)
    );
    assert_eq!(calls, 2);
}

fn pond(level: f32) -> WorldPond {
    WorldPond {
        version: 5,
        water_level: level,
        tiles: [0, 0, 32, 32],
        centre: [16., 16.],
        geometry_version: 3,
        surface: Vec::new(),
        nodes: vec![WaterNode {
            rect: [0., 0., 32., 32.],
            leaf: true,
            water: true,
            flags: 0,
            depth: 0,
            children: [-1; 4],
        }],
        roots: vec![vec![0]],
    }
}

#[test]
fn goals_jobs_and_filters_consult_different_surfaces() {
    let objects = NativeObjects::from_saved([]).unwrap();
    let package = lot_package(0., [0; 2]);
    let ponds = [pond(4.), pond(8.), pond(12.)];
    let mut world =
        SavedSearchWorld::new(&objects, &package, [0x77], Some(5.), &|_, _| Some(4.)).unwrap();
    world.candidate.sources.ponds = Some(&ponds);
    world.candidate.sources.bridge_layer = Some(true);
    world.candidate.sources.bridges =
        Some(&|x, _| Ok((x > 2.).then_some([[2., 6., 10.], [10., 9., 10.], [18., 6., 10.]])));
    // The first pond only touches the terrain. The second one wins.
    assert_eq!(world.pond_level_at(10., 10.), Ok(Some(8.)));
    assert_eq!(world.ground_height(10., 10.), Ok(5.));
    assert_eq!(world.surface_height_at(10., 10., 0, false, true), Ok(8.));
    assert_eq!(world.routing_height(10., 10., 0, true, true), 9.);
    assert_eq!(world.routing_height(10., 10., 0, false, true), 8.);
    assert_eq!(world.routing_height(10., 10., 0, true, false), 4.);
    // The deck lies below the pond but excludes it even then.
    assert!(world.routing_height(3., 10., 0, true, true) < 8.);
    assert_eq!(world.routing_height(1., 1., 0, true, true), 8.);
    assert_eq!(world.world_failure(), Ok(()));
}

#[test]
fn ordinary_and_expanded_world_edges_are_half_open() {
    let objects = NativeObjects::from_saved([]).unwrap();
    let package = lot_package(0., [0; 2]);
    let mut world =
        SavedSearchWorld::new(&objects, &package, [0x77], Some(4.), &|_, _| Some(99.)).unwrap();
    world.candidate.sources.extents = Some([0., 0., 2., 1.]);
    world.candidate.sources.ocean_lots = true;
    assert_eq!(world.terrain_height(2., 0., 0), Ok(-100.));
    assert_eq!(world.ground_height(2., 0.), Ok(4.));
    assert_eq!(world.ground_height(1., 1.), Ok(5.));
    assert_eq!(world.ground_height(1., 3.), Ok(4.));
    assert_eq!(world.ground_height(f32::NAN, 0.), Ok(4.));
    world.candidate.sources.ocean_lots = false;
    assert_eq!(world.ground_height(1., 1.), Ok(4.));
}

#[test]
fn centimetre_nudge_stays_in_the_original_lot_cell() {
    let objects = NativeObjects::from_saved([]).unwrap();
    let package = lot_package(0., [0; 2]);
    let ground = |_, _| Some(2.);
    let search = |minimum| {
        let mut world = SavedSearchWorld::new(&objects, &package, [0x77], None, &ground).unwrap();
        world.candidate.sources.extents = Some([minimum, minimum, 32., 32.]);
        world
    };
    let world = search(-16.);
    for point in [[-0.005, 1.], [1., -0.005]] {
        assert_eq!(world.ground_sample(point, 0, true, false, false), Ok(2.));
        assert_eq!(
            world
                .surface_sample(point, 0, false, false, false)
                .unwrap()
                .height,
            2.
        );
    }
    assert_eq!(world.floor_height_at(0., 0., 0, false), Ok(5.));
    assert_eq!(world.floor_height_at(2.005, 1., 0, false), Ok(5.));
    assert_eq!(search(-16.5).floor_height_at(-0.005, 1., 0, false), Ok(5.));
    assert_eq!(search(-14.).floor_height_at(2.005, 1., 0, false), Ok(5.));
}

#[test]
fn a_pond_floor_can_use_the_single_centimetre_nudge() {
    let objects = NativeObjects::from_saved([]).unwrap();
    let package = lot_package(0., [0; 2]);
    let world = SavedSearchWorld::new(&objects, &package, [0x77], None, &|_, _| Some(2.)).unwrap();
    assert_eq!(world.floor_height_at(2.005, 1., 0, false), Ok(5.));
    assert_eq!(world.floor_height_at(2.005, 1., 0, true), Ok(2.));
    assert_eq!(world.floor_height_at(2.015, 1., 0, false), Ok(2.));
    assert_eq!(world.terrain_height(2.005, 1., 0), Ok(5.));
    assert_eq!(world.routing_height(2.005, 1., 0, false, false), 5.);
    assert_eq!(world.ground_height(2.005, 1.), Ok(2.));
    assert_eq!(
        world.ground_sample([1., 1.], 0, false, false, false),
        Ok(2.)
    );
}

#[test]
fn flags_retain_the_lot_and_sea_even_when_a_pond_takes_over() {
    let objects = NativeObjects::from_saved([]).unwrap();
    let package = lot_package(0., [0; 2]);
    let ponds = [pond(12.)];
    let mut world =
        SavedSearchWorld::new(&objects, &package, [0x77], Some(9.), &|_, _| Some(3.)).unwrap();
    world.candidate.sources.ponds = Some(&ponds);
    let submerged = world
        .surface_sample([1., 1.], 0, false, true, true)
        .unwrap();
    assert_eq!(submerged.height, 12.);
    assert!(submerged.pond && submerged.water && submerged.sea && submerged.lot);
    assert!(!submerged.bridge);
    let dry = world
        .surface_sample([1., 1.], 2, false, false, true)
        .unwrap();
    assert_eq!(dry.height, 11.);
    assert!(dry.lot);
    assert!(!dry.pond && !dry.water && !dry.sea && !dry.bridge);
}

#[test]
fn deck_flags_distinguish_higher_ground_and_higher_water() {
    let objects = NativeObjects::from_saved([]).unwrap();
    let package = lot_package(0., [0; 2]);
    let mut world =
        SavedSearchWorld::new(&objects, &package, [], Some(7.), &|x, _| Some(x)).unwrap();
    world.candidate.sources.bridge_layer = Some(true);
    world.candidate.sources.bridges =
        Some(&|_, _| Ok(Some([[0., 4., 0.], [8., 10., 0.], [16., 4., 0.]])));
    let sea = world
        .surface_sample([0., 0.], 0, true, false, true)
        .unwrap();
    assert_eq!(world.ground_sample([0., 0.], 0, false, true, false), Ok(4.));
    assert_eq!(sea.height, 7.);
    assert!(sea.sea && sea.water && !sea.bridge);
    let deck = world
        .surface_sample([8., 0.], 0, true, false, true)
        .unwrap();
    assert_eq!(deck.height, 10.);
    assert!(deck.bridge && !deck.water && !deck.lot);
    let slope = world
        .surface_sample([16., 0.], 0, true, false, true)
        .unwrap();
    assert_eq!(slope.height, 16.);
    assert!(!slope.bridge && !slope.water && !slope.lot);
}

#[cfg(native_stubs)]
#[test]
fn mounted_roads_without_route_slots_still_block_the_pond() {
    use crate::road_network::Roads;
    use oh_formats::world_roads::{Bridge, Spline, WorldRoads};
    let objects = NativeObjects::from_saved([]).unwrap();
    let package = lot_package(0., [0; 2]);
    let mut routing = crate::saved_world_routing::routing_fixture(0, false);
    routing.extents = Some([0., 0., 32., 32.]);
    routing.ponds = vec![pond(8.)];
    routing.roads = Some(Roads::new(WorldRoads {
        roads: vec![Spline {
            points: [[0., 8.], [10., 8.], [20., 8.], [30., 8.]],
            texture_set: 0,
            flag: false,
            flag_b: false,
            flag_c: false,
            links: vec![],
        }],
        bridges: vec![Bridge {
            spline: 1,
            embedded: None,
            object: 0,
            flag: false,
        }],
        ..Default::default()
    }));
    let mut world = SavedSearchWorld::new(&objects, &package, [], Some(3.), &|_, _| {
        panic!("mounted access must use the collider")
    })
    .unwrap();
    world.routing = Some(&routing);
    assert_eq!(world.bridge_slots(0), Ok(None));
    assert_eq!(world.bridge_footprint(0, [15., 8.]), Ok(false));
    assert_eq!(world.bridge_layer(), Ok(true));
    assert_eq!(world.bridge_at(15., 8.), Ok(true));
    assert_eq!(world.bridge_at(15., 16.), Ok(false));
    assert_eq!(world.water_level_at(15., 8., true), Ok(None));
    assert_eq!(world.water_level_at(15., 8., false), Ok(Some(8.)));
    assert_eq!(world.open_water_height([15., 8.]), Ok(8.));
    assert_eq!(world.routing_height(15., 8., 0, true, true), 3.);
    assert_eq!(world.last_stage(), "goal.height");
    assert_eq!(world.routing_height(15., 16., 0, true, true), 8.);
    assert_eq!(world.world_failure(), Ok(()));
}

#[cfg(native_stubs)]
#[test]
fn mounted_limits_and_absent_road_layer_take_effect_without_source_callbacks() {
    let objects = NativeObjects::from_saved([]).unwrap();
    let package = lot_package(0., [0; 2]);
    let mut routing = crate::saved_world_routing::routing_fixture(0, false);
    routing.extents = Some([0., 0., 1., 1.]);
    let mut world =
        SavedSearchWorld::new(&objects, &package, [0x77], Some(3.), &|_, _| None).unwrap();
    world.routing = Some(&routing);
    assert_eq!(world.bridge_layer(), Ok(false));
    assert_eq!(world.pond_level_at(0.5, 0.5), Ok(None));
    assert_eq!(world.terrain_height(0.5, 0.5, 0), Ok(5.));
    assert_eq!(world.terrain_height(1., 0.5, 0), Ok(-100.));
    assert_eq!(world.routing_height(1., 0.5, 0, true, true), 3.);
    assert_eq!(world.world_failure(), Ok(()));
}
