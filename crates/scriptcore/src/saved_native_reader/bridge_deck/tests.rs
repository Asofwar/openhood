use oh_dbpf::{Package, PackageWriter, Tgi};
use oh_formats::{
    lot::RSLT_TYPE,
    world_roads::{Bridge, Spline, WorldRoads},
};
use oh_world::native_objects::NativeObjects;

use crate::{
    road_network::Roads,
    route_search::world::tests::object,
    save_resource_scope::mount_saved_world,
    saved_native_reader::{
        routes::direct_test::flat_ground, terrain_height, SavedNativeReader, READERS, TEST_WORLD,
    },
    saved_world_routing::routing_fixture,
};

const BRIDGE: u64 = 17;
const SLOTS: Tgi = Tgi {
    type_id: RSLT_TYPE,
    group: 0,
    instance: 17,
};

/// The three routing slots of a bridge object, in its own space.
fn slot_table(places: [[f32; 3]; 3]) -> Vec<u8> {
    let words = |values: &[u32]| -> Vec<u8> {
        let bytes = values.iter().flat_map(|value| value.to_le_bytes());
        bytes.collect()
    };
    let mut chunk = b"RSLT".to_vec();
    chunk.extend(words(&[4, 3, 0, 0, 0, 0]));
    chunk.extend(words(&[0x5D21_45D9, 0x9D23_E960, 0x9D1B_9A27, 0, 0, 0]));
    for [x, y, z] in places {
        let rows = [1., 0., 0., x, 0., 1., 0., y, 0., 0., 1., z];
        chunk.extend(words(&rows.map(f32::to_bits)));
    }
    chunk.extend(words(&[0]));
    let mut table = words(&[3, 1, 0, 0, 1, 1, 0, RSLT_TYPE, 0, 44, chunk.len() as u32]);
    table.extend(chunk);
    table
}

/// Asks for heights in a world that is flat at one metre. Its only bridge has
/// a saved spline along z = 4 from x = 2 to 14.
fn heights<const N: usize>(slots: bool, sea: f32, points: [([f32; 2], bool); N]) -> [f32; N] {
    heights_with_bridge_at(4., slots, sea, points)
}

/// [`heights`] with the bridge object at `z`, four metres beside its deck.
fn heights_with_bridge_at<const N: usize>(
    z: f32,
    slots: bool,
    sea: f32,
    points: [([f32; 2], bool); N],
) -> [f32; N] {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut writer = PackageWriter::new();
    // The deck lies four metres beside the spline, with a hump of two metres.
    let places = [[0., 2., 4.], [6., 4., 4.], [12., 2., 4.]];
    writer.add(SLOTS, &slot_table(places), false).unwrap();
    let package = Package::from_bytes(writer.finish().unwrap()).unwrap();
    let _resources = mount_saved_world(package.into(), None, None).unwrap();

    let mut bridge = object(BRIDGE, [2., 1., z], None);
    bridge.slot_resource = slots.then_some(SLOTS);
    let mut routing = routing_fixture(0, false);
    routing.heightmap = flat_ground().1;
    routing.sea_level = Some(sea);
    routing.roads = Some(Roads::new(WorldRoads {
        roads: vec![Spline {
            points: [[2., 4.], [6., 4.], [10., 4.], [14., 4.]],
            texture_set: 0,
            flag: false,
            flag_b: false,
            flag_c: false,
            links: vec![],
        }],
        bridges: vec![Bridge {
            spline: 1,
            embedded: None,
            object: BRIDGE,
            flag: false,
        }],
        ..Default::default()
    }));
    let _mounted = SavedNativeReader::mount(
        NativeObjects::from_saved([bridge]).unwrap(),
        [],
        vec![],
        0x99,
        vec![],
        Default::default(),
        Some(routing),
    )
    .unwrap();
    let heights = points.map(|([x, z], objects)| terrain_height(x, z, objects));
    let readers = READERS.lock().unwrap();
    let refused = &readers.active.as_ref().unwrap().unimplemented;
    assert!(refused.is_empty(), "{refused:?}");
    heights
}

#[test]
fn a_bridge_lifts_the_terrain_height_to_its_deck() {
    let points = [
        // The top and the start of the deck.
        ([8., 8.], true),
        ([2., 8.], true),
        // Only a query with objects sees the bridge.
        ([8., 8.], false),
        // The saved spline has no width of its own any more.
        ([8., 1.], true),
    ];
    assert_eq!(heights(true, 0., points), [5., 3., 1., 1.]);
}

#[test]
fn a_bridge_gives_no_height_outside_the_world() {
    // The deck lies two metres from the border and is six wide on each side.
    let points = [([8., 0.5], true), ([8., -1.], true)];
    assert_eq!(heights_with_bridge_at(-2., true, 0., points), [5., -100.]);
}

#[test]
fn a_bridge_without_slots_lies_on_the_ground_or_the_sea() {
    let points = [([8., 4.], true), ([8., 4.], false)];
    assert_eq!(heights(false, 0., points), [1., 1.]);
    assert_eq!(heights(false, 3., points), [3., 1.]);
}
