//! Shapes that cannot follow their object, and world footprints.

use super::*;

fn routing<R>(read: impl FnOnce(&crate::saved_world_routing::SavedWorldRouting) -> R) -> R {
    let readers = READERS.lock().unwrap();
    read(readers.active.as_ref().unwrap().routing.as_ref().unwrap())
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
