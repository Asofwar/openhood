//! Contours of the scripts around objects that are no Sims: boats, platforms,
//! slots of a lot and guarded places. The original adds such a contour to the
//! areas of the footprint and registers both together.

use super::*;
use native_objects::{DynamicFootprintKind::Discourage, NativeParent, NativeTransform};

const BOAT: u64 = 18;
const HIGH: bool = true;
const LOW: bool = false;

/// Corners of a contour east of an object at world X `x`.
fn corners(x: f32) -> [[f32; 3]; 4] {
    [[0.1, -0.4], [0.1, 0.4], [0.5, 0.4], [0.5, -0.4]].map(|[u, v]| [x + u, 0., 40.5 + v])
}

fn put(guid: u64, x: f32, high_impassable: bool, world: bool) {
    let kind = Discourage {
        high_impassable,
        placement: false,
    };
    let contour = Some((corners(x).to_vec(), world));
    assert!(change_dynamic_footprint(guid, kind, contour));
}

fn take(guid: u64) {
    let kind = Discourage {
        high_impassable: HIGH,
        placement: false,
    };
    assert!(change_dynamic_footprint(guid, kind, None));
}

fn with_reader<R>(use_it: impl FnOnce(&mut Reader) -> R) -> R {
    let mut readers = READERS.lock().unwrap();
    use_it(readers.active.as_mut().unwrap())
}

/// The first two groups of the owner's only registered shape.
fn groups(guid: u64) -> Option<[Vec<Vec<[f32; 2]>>; 2]> {
    with_reader(|reader| {
        let routing = reader.routing.as_ref()?;
        let settled = routing.settled().get(&guid);
        let settled = settled.filter(|_| !routing.owner_removed(guid))?;
        let shape = settled.shape()?;
        Some([0, 1].map(|at| shape.groups[at].contours.clone()))
    })
}

/// In the frame of the lot, whose corner is at world X 30, Z 40.
fn on_lot(x: f32) -> [[f32; 2]; 4] {
    corners(x).map(|[x, _, z]| [x - 30., z - 40.])
}

/// Owners whose shapes keep `follower` away from a point of the world.
fn world_owners(at: [f32; 2], follower: u64) -> Vec<u64> {
    with_reader(|reader| {
        let blockers = &reader.routing.as_ref().unwrap().blockers;
        let hits = blockers.point_overlaps(at, 0.01, true, follower, 0, |_| Ok(true));
        hits.unwrap().into_iter().map(|(_, owner)| owner).collect()
    })
}

/// A boat at world X `x` on the lot, whose footprint closes nothing itself.
fn mount_boat(x: f32) -> anyhow::Result<SavedNativeReader> {
    use crate::footprints::{FootprintState, SavedFootprint};
    let spatial = NativeSpatialComponents {
        footprint: true,
        steering: true,
        steering_kind: 4,
        slots: true,
        ..Default::default()
    };
    let mut boat = placed(BOAT, [x, 0., 40.5], spatial, None);
    boat.location = Some(native_objects::NativeLocation {
        x: x - 30.,
        z: 0.5,
        level: 0,
        flags: 0,
    });
    let mounted = mount_shape_owner_with(0, [boat])?;
    let saved = SavedFootprint {
        registered: true,
        angle: None,
        resources: [None; 2],
        states: Default::default(),
    };
    let state = FootprintState::new(saved, [None; 2]).context("footprint")?;
    let state = footprints::ObjectFootprint::Loaded(state);
    with_reader(|reader| reader.footprints.insert(BOAT, state));
    Ok(mounted)
}

/// The saved object of the fixture on the ground floor of its lot.
fn place_owner() {
    let location = native_objects::NativeLocation {
        x: 0.,
        z: 0.5,
        level: 0,
        flags: 0,
    };
    let placed = with_reader(|reader| reader.world.set_placement(17, 5, location));
    assert_eq!(placed, Some(()));
}

fn boat_on_lot(lot: u64) {
    with_reader(|reader| reader.locations.get_mut(&BOAT).unwrap().lot = lot);
}

#[test]
fn a_contour_joins_the_areas_of_a_saved_object_and_leaves_them() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.)])?;
    let mounted = mount_shape_owner()?;
    place_owner();
    carry_refusals();
    let both = |x: f32, dx: f32| {
        let [first, second] = groups(17).expect("a registered shape");
        assert!(second.is_empty());
        assert_outline(&first[..1], &shifted(dx));
        assert_outline(&first[1..], &on_lot(x));
    };
    put(17, 30., HIGH, false);
    assert_eq!(carry_refusals(), []);
    both(30., 0.);
    move_to(30.5);
    both(30.5, 0.5);
    set_hidden(true);
    assert_eq!(groups(17), None);
    set_hidden(false);
    both(30.5, 0.5);
    // Changed areas keep the contour.
    footprints::enable(17, 1, false);
    motion::recarry(17);
    let [first, _] = groups(17).expect("the contour alone");
    assert_outline(&first, &on_lot(30.5));
    footprints::enable(17, 1, true);
    motion::recarry(17);
    both(30.5, 0.5);

    // A low one lies in the second group.
    put(17, 30.5, LOW, false);
    let [first, second] = groups(17).expect("a registered shape");
    assert_outline(&first, &shifted(0.5));
    assert_outline(&second, &on_lot(30.5));

    take(17);
    assert_outline(&shape_outline(), &shifted(0.5));
    move_to(30.);
    assert_outline(&shape_outline(), &shifted(0.));
    assert_eq!(carry_refusals(), []);
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// The boats of Isla Paradiso are saved with the contour of a script as their
/// shape. Once a script takes the contour away, only the areas are left.
#[test]
fn a_saved_contour_does_not_come_back_as_the_shape_of_its_object() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.)])?;
    let mounted = mount_shape_owner()?;
    place_owner();
    // None of these areas makes the saved shape, and only the second is open.
    load_areas(&[(0x2, 1), (0x6, 0)])?;
    let areas = |dx: f32| shifted(1.5 + dx);
    move_to(30.5);
    put(17, 30.5, HIGH, false);
    take(17);
    assert_outline(&shape_outline(), &areas(0.5));
    // It leaves no place behind that every route would be refused for.
    let blockers = |at: f32| world_owners([at, 40.8], 99);
    assert_eq!(blockers(32.7), [17]);
    move_to(30.);
    assert_outline(&shape_outline(), &areas(0.));
    assert!(blockers(33.1).is_empty());
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// The scripts take the contour of a boat away before it moves and put it
/// back where the boat stops.
#[test]
fn a_boat_on_a_lot_has_its_contour_while_it_rests() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.)])?;
    let mounted = mount_boat(30.6)?;
    carry_refusals();
    assert_eq!(groups(BOAT), None);
    put(BOAT, 30.6, HIGH, true);
    let [first, _] = groups(BOAT).expect("a registered contour");
    assert_outline(&first, &on_lot(30.6));
    take(BOAT);
    assert_eq!(groups(BOAT), None);
    move_object_to(BOAT, 31.4, 0.);
    assert_eq!(groups(BOAT), None);
    put(BOAT, 31.4, HIGH, true);
    let [first, _] = groups(BOAT).expect("a registered contour");
    assert_outline(&first, &on_lot(31.4));

    assert_eq!(carry_refusals(), []);
    assert!(begin_initialization(mounted.handle()));
    assert!(begin_pending_adds(mounted.handle()));
    assert_eq!(destroy_saved(BOAT)?, Some(true));
    assert_eq!(groups(BOAT), None);
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// A script can give a contour to an object it created out of the world. The
/// original keeps no shape for an object without a manager.
#[test]
fn an_object_out_of_the_world_keeps_nobody_off() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.)])?;
    for (manager, owners) in [(None, vec![]), (Some(5), vec![BOAT])] {
        let mounted = mount_boat(40.)?;
        boat_on_lot(0);
        with_reader(|reader| {
            let created = DynamicObject {
                manager,
                ..Default::default()
            };
            reader.dynamic.insert(BOAT, created);
        });
        put(BOAT, 40., HIGH, true);
        assert_eq!(world_owners([40.3, 40.5], 99), owners, "{manager:?}");
        assert!(mounted.unsupported_calls()?.is_empty());
    }
    Ok(())
}

/// The state of the refused start: a boat outside every lot.
#[test]
fn a_boat_at_sea_keeps_others_off_but_not_itself() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.)])?;
    let mounted = mount_boat(40.)?;
    boat_on_lot(0);
    carry_refusals();
    let inside = |x: f32| [x + 0.3, 40.5];
    put(BOAT, 40., HIGH, true);
    assert_eq!(world_owners(inside(40.), 99), [BOAT]);
    assert!(world_owners(inside(40.), BOAT).is_empty());
    assert_eq!(groups(BOAT), None);

    take(BOAT);
    assert!(world_owners(inside(40.), 99).is_empty());
    move_object_to(BOAT, 44., 0.);
    boat_on_lot(0);
    assert!(world_owners(inside(44.), 99).is_empty());
    put(BOAT, 44., HIGH, true);
    assert_eq!(world_owners(inside(44.), 99), [BOAT]);

    // The next stop is on a lot.
    take(BOAT);
    move_object_to(BOAT, 30.6, 0.);
    boat_on_lot(5);
    put(BOAT, 30.6, HIGH, true);
    let [first, _] = groups(BOAT).expect("a registered contour");
    assert_outline(&first, &on_lot(30.6));
    assert!(world_owners(inside(44.), 99).is_empty());

    // Areas of the second group do not reach the world.
    take(BOAT);
    move_object_to(BOAT, 44., 0.);
    boat_on_lot(0);
    put(BOAT, 44., LOW, true);
    assert!(world_owners(inside(44.), 99).is_empty());
    assert_eq!(carry_refusals(), []);

    put(BOAT, 44., HIGH, true);
    assert!(begin_initialization(mounted.handle()));
    assert!(begin_pending_adds(mounted.handle()));
    assert_eq!(destroy_saved(BOAT)?, Some(true));
    assert!(world_owners(inside(44.), 99).is_empty());
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// Nothing on a vehicle or in the arms of a Sim is an obstacle.
#[test]
fn a_carried_object_has_no_contour_until_it_is_put_down() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.)])?;
    let mounted = mount_boat(30.6)?;
    place_owner();
    put(17, 30., HIGH, false);
    put(BOAT, 30.6, HIGH, true);
    assert!(groups(17).is_some());
    let aboard = NativeTransform {
        position: [0.; 3],
        rotation: [0., 0., 0., 1.],
        parent: Some(NativeParent {
            guid: BOAT,
            slot_hash: 1,
            flags: [0, 0],
        }),
    };
    let frame = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.]];
    let change = |change: &dyn Fn(&mut NativeObjects) -> bool| {
        with_reader(|reader| {
            let bases = motion::shape_bases(reader, 17);
            assert!(change(&mut reader.world));
            motion::register_again(reader, bases);
        });
    };
    change(&|world| {
        let attached = world.attach_with_record(17, aboard, frame, frame, false, false);
        attached == Some(native_objects::SlotAttachment::Attached)
    });
    assert_eq!(groups(17), None);
    change(&|world| world.detach_from_parent(17) == Some(true));
    assert!(groups(17).is_some_and(|[first, _]| first.len() == 2));
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// The engine itself makes the areas of stairs and platforms. Their shape
/// stays as it is, and the trace names the contour.
#[test]
fn a_contour_without_readable_areas_leaves_the_shape_alone() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.)])?;
    let mounted = mount_shape_owner()?;
    move_to(30.5);
    let unread = footprints::ObjectFootprint::Unavailable;
    with_reader(|reader| reader.footprints.insert(17, unread));
    carry_refusals();
    let before = shape_outline();
    put(17, 30.5, HIGH, true);
    assert_eq!(carry_refusals(), [(17, "contour_without_areas".to_owned())]);
    assert_eq!(shape_outline(), before);
    take(17);
    assert_eq!(shape_outline(), before);
    assert!(!is_stale());
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}
