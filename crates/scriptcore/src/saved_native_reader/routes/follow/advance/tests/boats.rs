//! A paddle boat on the water, outside every lot.

use super::*;
use crate::route_search::planner::path::segments::normalize;
use crate::saved_native_reader::{
    forget_sim_flags, routes::follow::start_route, set_sim_flags, with_route, SavedNativeReader,
    VisualBinding, TEST_WORLD,
};
use std::sync::{Arc, MutexGuard};

const BOAT: u64 = 0xF000_0000_0001_2140;
const SWIMMER: u64 = 0xF000_0000_0001_2141;
/// Boats of the scripts have the species of a boat and no age.
const SPECIES: u32 = 0xC00;
const WATER_PATH: u32 = 0x8D43_950A;
const START: [f32; 3] = [827.180_66, 10.100_451, 1169.971];
const LENGTH: f32 = 27.618_66;
const STEP: f32 = 0.125;
const RIG: oh_dbpf::Tgi = oh_dbpf::Tgi {
    type_id: oh_formats::types::RIG,
    group: 0,
    instance: BOAT,
};

struct Scene {
    route: u32,
    end: [f32; 3],
    _package: crate::save_resource_scope::SavedWorldMount,
    _mount: SavedNativeReader,
    _guard: MutexGuard<'static, ()>,
}

impl Drop for Scene {
    fn drop(&mut self) {
        forget_sim_flags(BOAT);
    }
}

fn boat() -> oh_world::native_objects::NativeObjectState {
    let mut boat = super::animated::walker(BOAT, START);
    boat.sacs = false;
    boat.spatial.steering_kind = 4;
    boat.spatial.footprint = true;
    let location = boat.location.as_mut().unwrap();
    location.level = i32::MAX;
    set_sim_flags(BOAT, Some(SPECIES));
    boat
}

/// A bend to the right of 77 nodes, as long as the refused path was.
fn bend() -> RoutingPath {
    let step = LENGTH / 77.;
    let mut at = START;
    let mut nodes = Vec::new();
    for index in 0..77_u8 {
        let (x, z) = (f32::from(index) * 0.01).sin_cos();
        nodes.push(PathNode {
            point: [at[0], at[1], at[2], 0.],
            direction: [x, 0., z, 0.],
            length: step,
            start_distance: step * f32::from(index),
            ..PathNode::default()
        });
        at = [at[0] + x * step, at[1], at[2] + z * step];
    }
    RoutingPath {
        nodes,
        length: LENGTH,
        hash: WATER_PATH,
        ..RoutingPath::default()
    }
}

/// The boat waits at the start of its planned path, with a swimmer who may
/// rest at its goal.
fn moored(occupied: bool) -> anyhow::Result<Scene> {
    let guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let path = bend();
    let end = path.end_point().unwrap();
    let swimmer = occupied.then(|| super::animated::walker(SWIMMER, end));
    let objects = [boat()].into_iter().chain(swimmer);
    let mount = SavedNativeReader::mount(
        NativeObjects::from_saved(objects)?,
        [],
        vec![],
        99,
        vec![],
        Default::default(),
        Some(crate::saved_world_routing::routing_fixture(7, false)),
    )?;
    let package = crate::route_search::world_lot::tests::lot_package_at(
        5,
        [30., 0., 40.],
        0.,
        [0; 2],
        &[0, 1, 2],
    );
    let mut writer = oh_dbpf::PackageWriter::new();
    for entry in 0..package.entries().len() {
        writer.copy_entry(&package, entry)?;
    }
    let rig = crate::saved_native_reader::look_target::tests::rig();
    writer.add(RIG, &rig, false)?;
    let package = oh_dbpf::Package::from_bytes(writer.finish()?)?;
    let package = crate::save_resource_scope::mount_saved_world(package.into(), None, None)?;
    let route = crate::saved_native_reader::routes::create::create(0x10003, 0);
    with_route(route, |route| {
        route.set_follower(BOAT);
        route.set_option(0x1000_2008_20A0_4510, true, false);
        let plan = route.prepare_start([0; 16]).0;
        plan.subpaths = Arc::from([path]);
        plan.end = Some(RouteEnd {
            position: end,
            forward: None,
        });
    })
    .unwrap();
    Ok(Scene {
        route,
        end,
        _package: package,
        _mount: mount,
        _guard: guard,
    })
}

/// Species, gender, age and style of the refused start.
fn spec() -> [u8; 16] {
    let words = [0xFB25_FFBC_u32, 0, 0, SPECIES];
    let mut bytes = [0; 16];
    for (to, word) in bytes.chunks_exact_mut(4).zip(words) {
        to.copy_from_slice(&word.to_le_bytes());
    }
    bytes
}

fn pose() -> NativeTransform {
    let readers = READERS.lock().unwrap();
    transform(readers.active.as_ref().unwrap(), BOAT).unwrap()
}

/// The events of the boat until its route ends, and the calls refused.
fn sail(mut each: impl FnMut(&Event)) -> (Vec<(u16, u32)>, BTreeMap<&'static str, usize>) {
    let mut seen = Vec::new();
    for frame in 1..=600 {
        assert!(advance_with(frame, STEP, &mut |event| {
            seen.push((event.kind, event.data[0]));
            each(&event);
            Ok(())
        }));
        if runs().unwrap().is_empty() {
            let readers = READERS.lock().unwrap();
            return (seen, refused_calls(readers.active.as_ref().unwrap()));
        }
    }
    panic!("the boat never arrived: {seen:?}");
}

#[test]
fn a_paddle_boat_starts_and_follows_its_route_to_the_end() -> anyhow::Result<()> {
    let scene = moored(false)?;
    assert!(start_route(scene.route, spec(), 3));
    let mut furthest = 0_f32;
    let (seen, refused) = sail(|event| furthest = furthest.max(event.travelled));
    assert_eq!(seen.last(), Some(&(5, 0)), "{seen:?}");
    assert!(seen.contains(&(3, 3)), "{seen:?}");
    assert!(!seen.iter().any(|&(kind, _)| kind == 18), "{seen:?}");
    assert_eq!(refused, BTreeMap::new());
    let at = pose();
    let left: [f32; 3] = std::array::from_fn(|i| at.position[i] - scene.end[i]);
    assert!(normalize([left[0], left[1], left[2], 0.]).1 <= 0.002);
    // The bow follows the bend.
    let [x, _, z] = rotate_vector(at.rotation, [0., 0., 1.]);
    assert!(x > 0.5 && z > 0.5, "{x} {z}");
    Ok(())
}

#[test]
fn a_paddle_boat_stops_where_it_is_told_to_and_starts_again() -> anyhow::Result<()> {
    let scene = moored(false)?;
    assert!(start_route(scene.route, spec(), 3));
    for frame in 1..=20 {
        assert!(advance_with(frame, STEP, &mut |_| Ok(())));
    }
    let moving = pose().position;
    assert_ne!(moving, START);
    assert!(super::super::super::stop_route(scene.route, 0));
    let (seen, _) = sail(|_| ());
    assert_eq!(seen, [(3, 2)]);
    assert_eq!(pose().position, moving);
    assert!(start_route(scene.route, spec(), 3));
    let (seen, _) = sail(|_| ());
    assert_eq!(seen.last(), Some(&(5, 0)));
    Ok(())
}

/// The original looks at the goal within fifteen metres, from the bow.
#[test]
fn a_paddle_boat_tells_the_scripts_of_a_swimmer_at_its_goal() -> anyhow::Result<()> {
    let scene = moored(true)?;
    assert!(start_route(scene.route, spec(), 3));
    let mut first = None;
    let (seen, refused) = sail(|event| {
        if event.kind == 18 {
            let readers = READERS.lock().unwrap();
            let boat = &readers.active.as_ref().unwrap().routes.followers[&BOAT];
            first.get_or_insert(LENGTH - boat.motion.distance());
        }
    });
    assert_eq!(refused, BTreeMap::new());
    assert!(seen.contains(&(18, 0)), "{seen:?}");
    let first = first.unwrap();
    assert!((14. ..=15.).contains(&first), "{first}");
    Ok(())
}

/// Before the first step the bow is taken two metres ahead, later half a one.
/// Without a rig the body keeps the axle of the common four-metre base.
#[test]
fn a_paddle_boat_looks_ahead_from_its_bow() -> anyhow::Result<()> {
    looks_ahead(true, 0.5)?;
    looks_ahead(false, 2.)
}

fn looks_ahead(rigged: bool, later: f32) -> anyhow::Result<()> {
    let scene = moored(false)?;
    if rigged {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        reader.animation_rigs.insert(BOAT, (RIG, false));
        reader.visual_bindings.insert(BOAT, VisualBinding::Stored);
    }
    assert!(start_route(scene.route, spec(), 3));
    let ahead = || {
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        let at = transform(reader, BOAT).unwrap();
        let from = reader.routes.followers[&BOAT].motion.reference(at);
        let [x, y, z] = std::array::from_fn(|i| from[i] - at.position[i]);
        normalize([x, y, z, 0.]).1
    };
    assert!((ahead() - 2.).abs() < 1e-3);
    assert!(advance_with(1, STEP, &mut |_| Ok(())));
    assert!((ahead() - later).abs() < 1e-3, "{rigged} {}", ahead());
    Ok(())
}
