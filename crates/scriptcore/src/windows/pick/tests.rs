use super::*;
use crate::ui_frame::LivePointerV1;
use crate::windows::{init_scene_with, MAIN_WINDOW};

const UNTOUCHED: Snapshot = Snapshot {
    point: [31, 47],
    object: 987,
    kind: 9,
    world: [5., 4., 3.],
    display: Some([9., 8., 7.]),
    cas_id: 6,
};

pub(in crate::windows) fn publish_sim(registry: &Mutex<WindowRegistry>, object: u64) {
    let pointer = lock(registry).cursor.pointer.unwrap();
    let sample = ScenePickV1 {
        pointer,
        kind: kind::SIM,
        object,
        world: [11., 8., 23.],
        cas_id: 7,
    };
    assert_eq!(publish(registry, sample), 1);
}

pub(in crate::windows) fn current_hit(
    registry: &Mutex<WindowRegistry>,
    scene: u32,
) -> ([i32; 2], u64) {
    let hit = read(registry, scene);
    (hit.point, hit.object)
}

#[allow(unsafe_code)]
fn read(registry: &Mutex<WindowRegistry>, handle: u32) -> Snapshot {
    let mut value = UNTOUCHED;
    let outputs = [
        std::ptr::addr_of_mut!(value.point[0]).cast(),
        std::ptr::addr_of_mut!(value.point[1]).cast(),
        std::ptr::addr_of_mut!(value.object).cast(),
        std::ptr::addr_of_mut!(value.kind).cast(),
        std::ptr::addr_of_mut!(value.world).cast(),
        value.display.as_mut().unwrap().as_mut_ptr().cast(),
        std::ptr::addr_of_mut!(value.cas_id).cast(),
    ];
    // SAFETY: Every slot points to a separate, initialized output of the ABI's type.
    unsafe { get_with(registry, handle, outputs) };
    value
}

#[test]
fn a_scene_starts_without_a_pointer_and_does_not_touch_display_position() {
    let registry = Mutex::new(WindowRegistry::new());
    let scene = init_scene_with(&registry, &|_| {}, 1024, 768).unwrap();
    assert_eq!(
        read(&registry, scene),
        Snapshot {
            point: [-1, -1],
            object: 0,
            kind: 0,
            world: [0.; 3],
            display: UNTOUCHED.display,
            cas_id: -1,
        }
    );
}

#[test]
fn a_pick_belongs_to_the_scene_that_received_it_and_survives_multiple_reads() {
    let registry = Mutex::new(WindowRegistry::new());
    let scene = init_scene_with(&registry, &|_| {}, 1024, 768).unwrap();
    let other = init_scene_with(&registry, &|_| {}, 640, 480).unwrap();
    let hit = Snapshot {
        point: [523, 481],
        object: 0xfedc_ba98_7654_3210,
        kind: 1,
        world: [31., 8., 23.],
        display: Some([11., 3., 10.]),
        cas_id: 77,
    };
    **lock(&registry)
        .windows
        .get_mut(&scene)
        .unwrap()
        .scene_pick
        .as_mut()
        .unwrap() = hit;
    assert_eq!(read(&registry, scene), hit);
    assert_eq!(read(&registry, other).point, [-1, -1]);
    assert_eq!(read(&registry, scene), hit);
    lock(&registry).windows.remove(&scene);
    for handle in [0, u32::MAX, MAIN_WINDOW, scene] {
        assert_eq!(read(&registry, handle), UNTOUCHED);
    }
}

fn hover(registry: &Mutex<WindowRegistry>, handle: u32) -> LivePointerV1 {
    let pointer = LivePointerV1 {
        handle,
        scene: 1,
        root_size: [640., 480.],
        position: [367.25, 123.75],
    };
    lock(registry).cursor.pointer = Some(pointer);
    pointer
}

#[test]
fn particle_pick_resolves_one_live_override_per_sample() -> anyhow::Result<()> {
    use crate::saved_native_reader::{destroy_dynamic, swarm, SavedNativeReader, TEST_WORLD};
    use oh_world::native_objects::{NativeObjectState, NativeObjects, NativeSpatialComponents};
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let sim = (1u64 << 41) | 93;
    let world = NativeObjects::from_saved([NativeObjectState {
        guid: sim,
        group: 7,
        group_origin: [0.; 3],
        group_heading: 0.,
        destination_frame: None,
        spatial: NativeSpatialComponents {
            sim: true,
            ..Default::default()
        },
        lighting_dimmer: None,
        sacs: false,
        audio: false,
        catalog: None,
        preset: None,
        visual: None,
        slot_resource: None,
        managed_record: None,
        location: None,
        transform: None,
    }])?;
    let _reader = SavedNativeReader::mount(world, [], vec![], 7, vec![], Default::default(), None)?;
    let registry = Mutex::new(WindowRegistry::new());
    let scene = init_scene_with(&registry, &|_| {}, 640, 480).unwrap();
    let effect = swarm::create(Some("source".into()));
    let target = swarm::create(Some("target".into()));
    assert!(target > u64::from(u32::MAX));
    let sample = ScenePickV1 {
        pointer: hover(&registry, scene),
        kind: kind::OBJECT,
        object: effect,
        world: [1., 2., 3.],
        cas_id: -1,
    };
    let pick = || {
        assert_eq!(publish(&registry, sample), 1);
        let hit = read(&registry, scene);
        assert_eq!(hit.world, sample.world);
        assert_eq!(hit.kind, kind::OBJECT);
        hit.object
    };
    assert_eq!(pick(), effect);
    assert_eq!(swarm::set_pick_overrider(0, target), 0);
    assert_eq!(swarm::set_pick_overrider(effect, target ^ (1 << 33)), 1);
    assert_eq!(pick(), effect);
    assert_eq!(swarm::set_pick_overrider(effect, target), 1);
    assert_eq!(swarm::set_pick_overrider(target, effect), 1);
    assert_eq!(pick(), target);
    assert_eq!(swarm::set_pick_overrider(effect, 0), 1);
    assert_eq!(pick(), effect);
    assert_eq!(swarm::set_pick_overrider(effect, target), 1);
    assert_eq!(pick(), target);
    assert_eq!(destroy_dynamic(target), Some(false));
    assert_eq!(read(&registry, scene).object, target);
    assert_eq!(pick(), effect);
    assert_eq!(swarm::set_pick_overrider(sim, effect), 0);
    assert_eq!(swarm::set_pick_overrider(effect, sim), 1);
    assert_eq!(publish(&registry, sample), 1);
    let hit = read(&registry, scene);
    assert_eq!(hit.object, sim);
    assert_eq!(hit.kind, kind::SIM);
    assert_eq!(hit.world, sample.world);
    Ok(())
}

#[test]
fn the_displayed_sample_replaces_the_previous_hit_even_when_the_ray_misses() {
    let registry = Mutex::new(WindowRegistry::new());
    let scene = init_scene_with(&registry, &|_| {}, 640, 480).unwrap();
    let pointer = hover(&registry, scene);
    let picked = ScenePickV1 {
        pointer,
        kind: kind::SIM,
        object: 0xfedc_ba98_7654_3210,
        world: [837.5, 4.25, 920.],
        cas_id: 7,
    };
    assert_eq!(publish(&registry, picked), 1);
    assert_eq!(
        read(&registry, scene),
        Snapshot {
            point: [367, 123],
            object: picked.object,
            kind: 9,
            world: picked.world,
            display: Some(picked.world),
            cas_id: 7,
        }
    );
    assert_eq!(publish(&registry, ScenePickV1::miss(pointer)), 1);
    assert_eq!(
        read(&registry, scene),
        Snapshot {
            point: [367, 123],
            display: UNTOUCHED.display,
            ..Default::default()
        }
    );
}

#[test]
fn stale_invalid_or_obscured_samples_cannot_write_a_scene() {
    let registry = Mutex::new(WindowRegistry::new());
    let scene = init_scene_with(&registry, &|_| {}, 640, 480).unwrap();
    let pointer = hover(&registry, scene);
    let mut sample = ScenePickV1::miss(pointer);
    let initial = read(&registry, scene);
    sample.kind = u32::MAX;
    assert_eq!(publish(&registry, sample), -1);
    sample.kind = kind::FLOOR;
    sample.world[2] = f32::NAN;
    assert_eq!(publish(&registry, sample), -1);
    sample.world[2] = 17.;
    lock(&registry).cursor.pointer = None;
    assert_eq!(publish(&registry, sample), 0);
    lock(&registry).cursor.pointer = Some(LivePointerV1 {
        scene: 0,
        ..pointer
    });
    assert_eq!(publish(&registry, sample), 0);
    lock(&registry).cursor.pointer = Some(LivePointerV1 {
        position: [1., 1.],
        ..pointer
    });
    assert_eq!(publish(&registry, sample), 0);
    assert_eq!(read(&registry, scene), initial);
    sample.pointer = hover(&registry, MAIN_WINDOW);
    assert_eq!(publish(&registry, sample), 0);
    sample.pointer = hover(&registry, scene);
    lock(&registry).windows.remove(&scene);
    assert_eq!(publish(&registry, sample), 0);
}

#[test]
fn ordinary_objects_keep_their_type_on_streets_but_bridge_decks_are_roads() {
    use oh_formats::world_roads::{Spline, WorldRoads};
    let path = |z| Spline {
        points: [[0., z], [10., z], [20., z], [30., z]],
        texture_set: 0,
        flag: false,
        flag_b: false,
        flag_c: false,
        links: Vec::new(),
    };
    let roads = Roads::new(WorldRoads {
        roads: vec![path(0.)],
        sidewalks: vec![path(20.)],
        ..Default::default()
    });
    let surface = |z| road_kind(kind::TERRAIN, [15., z], &roads, || unreachable!());
    assert_eq!(surface(3.9), kind::STREET);
    assert_eq!(surface(5.), kind::SIDEWALK);
    assert_eq!(surface(14.), kind::TERRAIN);
    assert_eq!(surface(20.), kind::SIDEWALK);
    let object = |bridge| road_kind(kind::OBJECT, [15., 1.], &roads, || bridge);
    assert_eq!(object(false), kind::OBJECT);
    assert_eq!(object(true), kind::STREET);
}
