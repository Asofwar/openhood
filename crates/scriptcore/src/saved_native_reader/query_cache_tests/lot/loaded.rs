//! Shapes of objects whose saved routing data does not fit them, and of saved
//! objects that leave the world and return.

use super::*;

const SOLD: u64 = 77;

/// Runs the step of the load that looks for shapes that do not fit.
fn load() -> Vec<u64> {
    let mut readers = READERS.lock().unwrap();
    footprints::outdated::register(readers.active.as_mut().unwrap())
}

/// The record of the owner has another place than the saved routing data.
fn record_at(x: f32) {
    use crate::saved_world_routing::SavedWorldRouting;
    let mut spare = SavedWorldRouting::shoreline_fixture_on(0).unwrap();
    change_routing(|routing| std::mem::swap(routing, &mut spare));
    set_position_of(17, [x, 0., 40.5]);
    change_routing(|routing| *routing = spare);
    let mut readers = READERS.lock().unwrap();
    readers.active.as_mut().unwrap().shape_poses.clear();
}

fn routing<R>(read: impl FnOnce(&crate::saved_world_routing::SavedWorldRouting) -> R) -> R {
    let readers = READERS.lock().unwrap();
    read(readers.active.as_ref().unwrap().routing.as_ref().unwrap())
}

fn assert_ground(dx: f32) {
    assert!(!is_stale());
    let shapes = built_shapes().expect("built shapes");
    let [(0, [ground, second], 1)] = &shapes[..] else {
        panic!("{shapes:?}");
    };
    assert!(second.is_empty());
    assert_outline(ground, &shifted(dx));
}

#[test]
fn saved_shapes_that_fit_stay() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.)])?;
    let _mounted = mount_shape_owner()?;
    assert!(load().is_empty());
    assert!(!is_stale());
    assert_eq!(built_shapes(), None);
    Ok(())
}

/// The record has the open landing area, the saved shapes do not.
#[test]
fn a_save_made_during_a_dive_has_the_landing_area() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.)])?;
    let mounted = mount_shape_owner()?;
    change_routing(|routing| {
        routing.add_floor_shape(5, 1, 1, &shifted(1.5)).unwrap();
    });
    load_areas(&[(0x6, 0), (0x6, 1), (0xe, 1)])?;
    assert_eq!(load(), [17]);
    let landing = || {
        assert!(!is_stale());
        let shapes = built_shapes().expect("built shapes");
        let [(0, [ground, _], _), (1, [upper, landing], _)] = &shapes[..] else {
            panic!("{shapes:?}");
        };
        assert_outline(ground, &shifted(0.));
        assert_outline(upper, &shifted(1.5));
        landing.clone()
    };
    assert_outline(&landing(), &shifted(3.));
    // The saved shapes do not come back with the flags of the save.
    footprints::enable(17, 3, false);
    assert!(landing().is_empty());
    footprints::enable(17, 3, true);
    assert_outline(&landing(), &shifted(3.));
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// The other way round: the landing area was closed after the first save.
#[test]
fn a_closed_area_of_the_saved_second_group_is_open_ground() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.)])?;
    let _mounted = mount_shape_owner()?;
    load_areas(&[(0xa, 0)])?;
    change_routing(|routing| routing.use_second_group(5, 1).unwrap());
    assert_eq!(load(), [17]);
    assert!(!is_stale());
    assert_eq!(built_shapes(), Some(Vec::new()));
    Ok(())
}

/// The saved contour of a Sim holds only while it lies around the Sim. A stray
/// one would follow later moves at the distance that it has now.
#[test]
fn a_sim_that_left_its_saved_contour_has_none() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.)])?;
    let sim = NativeSpatialComponents {
        sim: true,
        footprint: true,
        ..Default::default()
    };
    let mounted = mount_shape_owner_as(sim, 0, None)?;
    let removed = || routing(|routing| routing.owner_removed(17));
    record_at(30.7);
    assert!(load().is_empty());
    assert!(!removed());

    // Still on its lot, which is one tile wide.
    record_at(30.1);
    assert_eq!(load(), [17]);
    assert!(removed());
    move_to(30.9);
    assert!(removed());
    assert!(!is_stale());
    // One that comes back lies around the Sim.
    set_hidden(true);
    set_hidden(false);
    assert!(!removed());
    assert!(!is_stale());
    let outline = shape_outline().concat();
    // In the frame of the lot, whose corner is at 30 and 40.
    for (axis, at) in [(0, 0.9), (1, 0.5)] {
        let sum: f32 = outline.iter().map(|point| point[axis]).sum();
        let centre = sum / outline.len() as f32;
        assert!((centre - at).abs() < 0.01, "{outline:?}");
    }
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn the_load_tells_which_shapes_could_not_be_built() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.)])?;
    let mounted = mount_shape_owner()?;
    record_at(30.5);
    change_routing(|routing| routing.drop_fixture_spaces(5));
    set_location_lot(6);
    let found = mounted.register_outdated_shapes()?;
    assert_eq!((found.owners, found.refused), (vec![17], vec![17]));
    Ok(())
}

#[test]
fn an_object_moved_before_the_save_stands_at_its_new_place() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.)])?;
    let mounted = mount_shape_owner()?;
    record_at(30.5);
    assert_eq!(load(), [17]);
    assert_ground(0.5);
    // Back at the place of the old shape, and with other flags.
    shapes_at(30.).context("refused")?;
    assert_ground(0.);
    footprints::enable(17, 1, false);
    assert_eq!(built_shapes(), Some(Vec::new()));
    footprints::enable(17, 1, true);
    assert_ground(0.);
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// The routing data still has the shape of a sold object and none of a
/// bought one.
#[test]
fn a_bought_object_takes_its_place_and_a_sold_one_leaves_it() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.)])?;
    let mounted = mount_shape_owner()?;
    change_routing(|routing| routing.give_shape_to(5, 1, SOLD).unwrap());
    record_at(30.5);
    assert_eq!(load(), [17, SOLD]);
    assert_ground(0.5);
    assert!(routing(|routing| routing.owner_removed(SOLD)));
    // It moves, changes and hides like any other object.
    shapes_at(30.25).context("refused")?;
    assert_ground(0.25);
    footprints::enable(17, 1, false);
    assert_eq!(built_shapes(), None);
    footprints::enable(17, 1, true);
    assert_ground(0.25);
    set_hidden(true);
    set_position_of(17, [30.75, 0., 40.5]);
    assert!(routing(|routing| routing.owner_removed(17)));
    set_hidden(false);
    assert_ground(0.75);
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// A bought object whose area is closed needs no shape until it opens.
#[test]
fn an_area_that_opens_after_the_load_gives_a_bought_object_its_shape() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.)])?;
    let mounted = mount_shape_owner()?;
    change_routing(|routing| routing.give_shape_to(5, 1, SOLD).unwrap());
    load_areas(&[(0x2, 0)])?;
    assert_eq!(load(), [SOLD]);
    assert_eq!(built_shapes(), None);
    footprints::enable(17, 1, true);
    assert_ground(0.);
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// One that was saved outside every lot has no shape to build yet.
#[test]
fn an_object_saved_outside_every_lot_gets_its_shape_on_one() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.)])?;
    let mounted = mount_shape_owner()?;
    change_routing(|routing| routing.give_shape_to(5, 1, SOLD).unwrap());
    set_location_lot(0);
    assert_eq!(load(), [SOLD]);
    assert!(!is_stale());
    assert_eq!(built_shapes(), None);
    set_location_lot(5);
    move_to(30.5);
    assert_ground(0.5);
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// The shape of an object that was hidden before the save stays away, and
/// comes back where the object stands.
#[test]
fn an_object_hidden_before_the_save_takes_no_place() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.)])?;
    let mounted = mount_shape_owner()?;
    record_at(30.5);
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        let Some(footprints::ObjectFootprint::Loaded(state)) = reader.footprints.get_mut(&17)
        else {
            panic!("no footprint");
        };
        state.registered = false;
    }
    assert_eq!(load(), [17]);
    assert!(routing(|routing| routing.owner_removed(17)));
    set_hidden(false);
    assert_ground(0.5);
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// The game registers the footprint again when a manager takes the object
/// back, as it does with a toy that comes out of an inventory.
#[test]
fn a_saved_object_put_back_into_the_world_takes_its_place() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.)])?;
    let mounted = mount_shape_owner()?;
    remove_object_from_manager(17);
    assert!(routing(|routing| routing.owner_removed(17)));
    set_position_of(17, [30.5, 0., 40.5]);
    add_object_to_manager(17);
    assert!(!routing(|routing| routing.owner_removed(17)));
    assert_ground(0.5);
    // One that is hidden returns when it is shown.
    remove_object_from_manager(17);
    set_hidden(true);
    add_object_to_manager(17);
    assert!(routing(|routing| routing.owner_removed(17)));
    set_hidden(false);
    assert_ground(0.5);
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// Without its areas the second group cannot follow the object.
#[test]
fn a_second_group_without_readable_areas_refuses_the_move() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _mounted = mount_shape_owner()?;
    change_routing(|routing| routing.use_second_group(5, 1).unwrap());
    READERS
        .lock()
        .unwrap()
        .active
        .as_mut()
        .unwrap()
        .footprints
        .remove(&17);
    carry_refusals();
    move_to(30.5);
    assert!(is_stale());
    assert_eq!(carry_refusals(), [(17, "several_groups".to_owned())]);
    Ok(())
}

/// Outside every lot only the world footprint is left. Nothing refuses.
#[test]
fn a_world_footprint_leaves_no_shape_on_the_lot() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.)])?;
    let mounted = mount_shape_owner()?;
    load_areas(&[(0xe, 0), (0x6, 0)])?;
    change_routing(|routing| routing.use_second_group(5, 1).unwrap());
    carry_refusals();
    footprints::hidden_with_world(17, 2);
    set_location_lot(0);
    move_to(40.);
    footprints::hidden_with_world(17, 0);
    assert_eq!(carry_refusals(), []);
    assert!(!is_stale());
    assert!(routing(|routing| routing
        .blockers
        .exterior_info(17)
        .is_some()));
    assert_eq!(routing(|routing| routing.misplaced().count()), 0);
    assert_eq!(built_shapes(), Some(Vec::new()));
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}
