//! Exercise the planning frame and its saved-world adapters on dry ground.

use super::*;
use crate::{
    route_plan::status,
    route_search::{height::terrain::Terrain, planner::world_grid::WorldGrid},
    saved_routes::tests::{assign_follower, fixture},
};
use oh_dbpf::{PackageWriter, Tgi};
use oh_formats::{
    lot::world_ground,
    save_native::route::{Destination, DestinationShape, RouteGoal},
    types,
    world_heightmap::WorldHeightmap,
};
use oh_world::native_objects::{NativeObjects, NativeTransform};

fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// One collision block with two triangles, flat at one metre. The synthetic
/// package is decoded by the same reader that supplies heights to live jobs.
pub(in crate::saved_native_reader) fn flat_ground() -> (Package, WorldHeightmap) {
    let mut map = words(&[257, 257, 1_f32.to_bits(), 1_f32.to_bits(), 1]);
    map.extend((0..257 * 257).flat_map(|_| 1_u16.to_le_bytes()));
    let mut layers = 11_u16.to_le_bytes().to_vec();
    layers.extend(words(&[0, 256, 256, 1, 2, 1, types::DDS, 0, 0, 0, 0]));
    let mut mesh = words(&[0x100, 1, 4, 6]);
    mesh.extend(words(&[1_f32.to_bits(); 3]));
    mesh.extend(
        [-128_i16, -1, -128, 128, 1, 128]
            .into_iter()
            .flat_map(i16::to_le_bytes),
    );
    mesh.extend(words(&[2 << 22, 0]));
    mesh.extend(
        [-128_i16, 0, -128, -128, 0, 128, 128, 0, 128, 128, 0, -128]
            .into_iter()
            .flat_map(i16::to_le_bytes),
    );
    mesh.extend(
        [0_u16, 1, 2, 0, 2, 3]
            .into_iter()
            .flat_map(u16::to_le_bytes),
    );
    let mut block = words(&[
        1,
        1,
        0,
        0,
        1,
        0,
        0,
        types::WORLD_TERRAIN_COLLISION,
        1,
        44,
        mesh.len() as u32,
    ]);
    block.extend(mesh);
    let mut package = PackageWriter::new();
    for (type_id, group, instance, bytes) in [
        (world_ground::TEXTURES, 0, 1, layers),
        (types::WORLD_TERRAIN_COLLISION, 1, 0, block),
    ] {
        package
            .add(
                Tgi {
                    type_id,
                    group,
                    instance,
                },
                &bytes,
                false,
            )
            .unwrap();
    }
    (
        Package::from_bytes(package.finish().unwrap()).unwrap(),
        WorldHeightmap::parse(&map).unwrap(),
    )
}

fn plan(reader: &Reader, package: &Package, route: &mut SavedRoute) -> Attempt {
    search(
        reader,
        Some(package),
        route.filter_copy(),
        route.goal_ordinal(),
        &mut NativeRandom::new(1),
        Some(&PortalCalls::new(5)),
        reader.routes.trace.is_some(),
        |search| route.replan_from_position([2., 1., 1.], Ok(None), search),
    )
}

/// Runs under the mounted-reader test's lock. Neither route entry may attempt
/// to acquire it again while resolving terrain, filters or a path.
pub(super) fn check(reader: &mut Reader, handle: u32, target: u64) {
    let (package, heightmap) = flat_ground();
    let routing = reader.routing.as_mut().unwrap();
    routing.terrain = Terrain::read(&package, &package, &heightmap).unwrap();
    routing.heightmap = heightmap;
    routing.extents = Some([0., 0., 16., 16.]);
    routing.sea_level = Some(0.);
    assert_eq!(routing.terrain.height(2., 1.), Ok(1.));
    let mut route = fixture(Some(
        RouteGoal {
            destination_version: 4,
            destinations: vec![Destination {
                tag: 17,
                weight: 1.,
                score_function_weights: vec![],
                shape: DestinationShape::Point {
                    position: [4., 0., 1.],
                    direction: [1., 0., 0.],
                },
            }],
            trailing_word: 0,
            trailing_objects: [0; 2],
            trailing_values: vec![],
        }
        .into(),
    ));
    let missing_grid = plan(reader, &package, &mut route);
    assert_eq!(missing_grid.outcome, Err(Unsupported));
    assert_eq!(missing_grid.stage, "plan.grid");
    assert_eq!(route.dest_point(), None);

    // Four land cells per row and one separator cell.
    reader.routing.as_mut().unwrap().grid = WorldGrid {
        width: 5,
        height: 4,
        cells: vec![[0, 0]; 20],
        ..WorldGrid::default()
    };
    let original_trace = std::mem::replace(&mut reader.routes.trace, Trace::new(Some("1")));
    let planned = plan(reader, &package, &mut route);
    reader.routes.trace = original_trace;
    assert!(planned
        .plan_trace
        .contains("plan_start=2,1,0 plan_goal=4,1,0 plan_goals=1 "));
    assert_eq!(
        planned.status(),
        status::SUCCEEDED,
        "stage = {}",
        planned.stage
    );
    let bytes = planned.outcome.unwrap();
    assert_eq!(f32::from_le_bytes(bytes[28..32].try_into().unwrap()), 2.);
    assert_eq!(route.path_start(0), [2., 1., 1.]);
    assert_eq!(route.dest_point(), Some([4., 1., 1.]));
    assert!(!route.stop_following(None, 2));

    // Plan from the same start through the registered route and its actual follower.
    let object = reader.world.handle_for_guid(target).unwrap();
    let mut follower = reader.world.get(object).unwrap().clone();
    follower.destination_frame = Some(Default::default());
    follower.transform = Some(NativeTransform {
        position: [2., 1., 1.],
        rotation: [0., 0., 0., 1.],
        parent: None,
    });
    follower.location.as_mut().unwrap().level = 0;
    let world = std::mem::replace(
        &mut reader.world,
        NativeObjects::from_saved([follower]).unwrap(),
    );
    assert_eq!(
        reader.world.world_pose(target).unwrap().position,
        [2., 1., 1.]
    );
    assign_follower(&mut route, target);
    route.set_loop_start(0);
    assert!(route.is_loop());
    let slot = reader.object_handles[&handle];
    let previous = reader.payloads[slot].replace(SavedPayload::Route(Box::new(route).into()));
    refusals::tests::mounted(reader, &package, handle, target);
    // X moves one metre toward the goal. The terrain fixes the start at Y=1.
    let from_point = run_plan(
        reader,
        Some(&package),
        handle,
        Request::PlanFromPoint([3., 41., 1.]),
        &PortalCalls::new(5),
    )
    .unwrap();
    let mut shorter = bytes;
    shorter[28..32].copy_from_slice(&1_f32.to_le_bytes());
    assert_eq!(from_point, shorter);
    let Some(SavedPayload::Route(route)) = &reader.payloads[slot] else {
        unreachable!()
    };
    assert_eq!(route.borrow().path_start(0), [3., 1., 1.]);
    assert!(!route.borrow().is_loop());
    route.borrow_mut().set_loop_start(0);
    let result = run_plan(
        reader,
        Some(&package),
        handle,
        Request::Plan,
        &PortalCalls::new(5),
    );
    assert_eq!(result, Ok(bytes));
    let Some(SavedPayload::Route(route)) = std::mem::replace(&mut reader.payloads[slot], previous)
    else {
        unreachable!()
    };
    reader.world = world;
    let route = *route.into_inner();
    assert_eq!(route.num_paths(), 1);
    assert!(!route.is_loop());
    super::obstruction::tests::mounted(reader, handle, target, &route, package);
    super::follow::tests::mounted(reader, handle, target, route);
}
