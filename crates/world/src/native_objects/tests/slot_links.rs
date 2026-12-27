use super::{
    object, NativeLocation, NativeObjectState, NativeObjects, NativeParent, NativeTransform, Result,
};
use crate::native_objects::{attachment::NativeSlotFrame, effect::Effect};

const SEAT: u32 = 0x8401_0000;
const SLOT: [[f32; 4]; 3] = [[0., 0., 1., 0.], [0., 1., 0., 2.], [-1., 0., 0., 1.]];

fn owner(guid: u64) -> NativeObjectState {
    let mut state = object(guid, None);
    state.spatial.slots = true;
    state
}

fn child(guid: u64, parent: u64, slot_hash: u32, flags: [u8; 2]) -> NativeObjectState {
    let mut state = owner(guid);
    state.transform.as_mut().unwrap().parent = Some(NativeParent {
        guid: parent,
        slot_hash,
        flags,
    });
    state
}

fn children(world: &NativeObjects, owner: u64, slot: u32) -> Vec<u64> {
    world.slot_children(owner, slot).collect()
}

fn seat(guid: u64) -> NativeParent {
    NativeParent {
        guid,
        slot_hash: SEAT,
        flags: [1, 0],
    }
}

#[test]
fn live_seat_tracks_motion_and_releases_the_world_pose() -> Result<()> {
    use crate::native_objects::SlotAttachment::*;
    let mut world = NativeObjects::from_saved([owner(1), owner(3)])?;
    let mut vehicle = owner(2);
    vehicle.spatial.steering = true;
    let car = world.insert_dynamic(vehicle)?;
    assert_eq!(world.attach_to_slot(1, seat(2), SLOT, true), Some(Attached));
    assert_eq!(world.slot_occupant(2, SEAT), Some(1));
    assert_eq!(world.world_pose(1).unwrap().position, [1., 4., 4.]);
    assert!(world.set_dynamic_position(car, [5., 6., 7.]));
    assert_eq!(world.world_pose(1).unwrap().position, [5., 8., 8.]);
    let rotation = [0., 1., 0., 0.];
    assert_eq!(world.set_dynamic_rotation(car, rotation), Some(true));
    assert_eq!(world.world_pose(1).unwrap().position, [5., 8., 6.]);
    assert_eq!(
        world.set_route_pose(2, [2., 3., 4.], rotation, |_, _| None),
        Some(true)
    );
    assert_eq!(world.world_pose(1).unwrap().position, [2., 5., 3.]);
    let pose = world.saved_world_transform(1).unwrap();
    assert_eq!(world.detach_from_parent(1), Some(true));
    assert_eq!(world.slot_occupant(2, SEAT), None);
    assert!(world.set_dynamic_position(car, [6., 8., 10.]));
    assert_eq!(world.saved_world_transform(1), Some(pose));
    Ok(())
}

#[test]
fn slot_transfer_is_atomic_and_moves_the_whole_chain_once() -> Result<()> {
    use crate::native_objects::SlotAttachment::*;
    let mut world = NativeObjects::from_saved_with_slots(
        [owner(1), child(2, 1, SEAT, [1, 0]), owner(3)],
        [((1, SEAT), SLOT)],
    )?;
    let bag = world.insert_dynamic(owner(4))?;
    assert_eq!(world.attach_to_slot(4, seat(2), SLOT, true), Some(Attached));
    let original = world.world_pose(4).unwrap().position;
    assert_eq!(world.attach_to_slot(1, seat(4), SLOT, true), Some(Cycle));
    assert_eq!(world.attach_to_slot(4, seat(1), SLOT, true), Some(Occupied));
    assert_eq!(
        world.attach_to_slot(2, seat(3), SLOT, false),
        Some(NotContainment)
    );
    world.set_slot_enabled(3, SEAT, false);
    assert_eq!(world.attach_to_slot(2, seat(3), SLOT, true), Some(Disabled));
    assert_eq!(world.world_pose(4).unwrap().position, original);
    assert_eq!(world.slot_occupant(1, SEAT), Some(2));
    world.set_slot_enabled(3, SEAT, true);
    assert_eq!(world.attach_to_slot(2, seat(3), SLOT, true), Some(Attached));
    assert_eq!(world.slot_occupant(1, SEAT), None);
    assert_eq!(world.slot_occupant(3, SEAT), Some(2));
    world.set_slot_enabled(3, SEAT, false);
    let free = NativeParent {
        flags: [0, 0],
        ..seat(3)
    };
    assert_eq!(world.attach_to_slot(2, free, SLOT, true), Some(Unchanged));
    assert_eq!(world.slot_occupant(3, SEAT), Some(2));
    assert_eq!(world.set_saved_position(3, [10., 9., 5.]), Some(true));
    assert_eq!(world.world_pose(4).unwrap().position, [11., 13., 6.]);
    assert_eq!(world.detach_from_parent(4), Some(true));
    assert_eq!(
        world.get(bag).unwrap().world_position(),
        Some([11., 13., 6.])
    );
    assert_eq!(world.attach_to_slot(4, seat(2), SLOT, true), Some(Attached));
    assert_eq!(children(&world, 2, SEAT), [4]);
    assert_eq!(world.detach_from_parent(4), Some(true));
    world.set_slot_enabled(3, SEAT, true);
    assert_eq!(world.attach_to_slot(4, free, SLOT, false), Some(Attached));
    assert_eq!(children(&world, 3, SEAT), [2, 4]);
    assert_eq!(world.slot_occupant(3, SEAT), Some(2));
    assert!(world.remove_dynamic(bag));
    assert_eq!(children(&world, 3, SEAT), [2]);
    Ok(())
}

#[test]
fn parent_visibility_uses_the_immediate_parent_and_propagates_only_changed_bits() -> Result<()> {
    use crate::native_objects::appearance::Appearance;
    let mut world = NativeObjects::from_saved_with_slots(
        [
            owner(1),
            child(2, 1, SEAT, [1, 0]),
            child(3, 2, SEAT, [0, 1]),
            child(4, 1, SEAT, [0, 0]),
            child(5, 4, SEAT, [0, 0]),
        ],
        [((1, SEAT), SLOT)],
    )?;
    let model = Appearance::from_catalog(true, true);
    world.restore_appearance(1, model.with_saved_visibility(0x810));
    for id in [2, 3, 5] {
        world.restore_appearance(id, model);
    }
    assert!(world.object_hidden(1));
    assert!(!world.reset_parent_visibility(0));
    assert!(!world.reset_parent_visibility(4));
    assert!(!world.reset_parent_visibility(5));
    assert!(world.reset_parent_visibility(2));
    assert!(!world.object_hidden(2));
    assert!(!world.model_draw_state(2).unwrap().hidden);
    world.advance_material_blends(0.);
    for id in [2, 3] {
        assert!(world.model_draw_state(id).unwrap().hidden);
        assert!(
            world
                .get(world.handle_for_guid(id).unwrap())
                .unwrap()
                .spatial
                .query_visible
        );
    }
    let revision = world.revision();
    assert!(!world.reset_parent_visibility(2));
    assert_eq!(world.revision(), revision);
    assert!(world.detach_from_parent(2).unwrap());
    world.advance_material_blends(0.);
    for id in [2, 3, 5] {
        assert!(!world.model_draw_state(id).unwrap().hidden);
    }
    Ok(())
}

#[test]
fn the_scene_model_alone_can_be_hidden_until_a_gate_changes() -> Result<()> {
    use crate::native_objects::appearance::Appearance;
    let mut world = NativeObjects::from_saved([owner(1), child(2, 1, SEAT, [0, 0]), owner(3)])?;
    for id in [1, 2] {
        world.restore_appearance(id, Appearance::from_catalog(true, true));
    }
    assert!(world.show_scene_model(1, false));
    // The third object has no model and the fourth does not exist.
    assert!(!world.show_scene_model(3, false));
    assert!(!world.show_scene_model(4, false));
    world.advance_material_blends(0.);
    assert!(world.model_draw_state(1).unwrap().hidden);
    assert!(!world.model_draw_state(2).unwrap().hidden);
    assert!(!world.object_hidden(1));
    assert!(world.show_scene_model(1, true));
    world.advance_material_blends(0.);
    assert!(!world.model_draw_state(1).unwrap().hidden);
    Ok(())
}

#[test]
fn parent_visibility_is_independent_of_self_hiding_and_the_scene_only_gate() -> Result<()> {
    use crate::native_objects::appearance::Appearance;
    let mut bare = owner(3);
    bare.transform = None;
    let mut world = NativeObjects::from_saved([owner(1), child(2, 1, SEAT, [0, 0]), bare])?;
    let model = Appearance::from_catalog(true, true);
    world.restore_appearance(1, model.with_saved_visibility(0x11));
    world.restore_appearance(2, model.with_saved_visibility(0x801));
    world.restore_appearance(3, model.with_saved_visibility(0x801));
    assert!(!world.reset_parent_visibility(3));
    assert!(world.reset_parent_visibility(2));
    world.advance_material_blends(0.);
    assert!(world.model_draw_state(1).unwrap().hidden);
    assert!(!world.model_draw_state(2).unwrap().hidden);
    assert!(world.set_object_visible(2, false));
    assert!(world.set_object_visible(1, false));
    assert!(world.set_object_visible(1, true));
    assert!(world.object_hidden(2));
    assert!(!world.reset_parent_visibility(2));
    world.advance_material_blends(0.);
    assert!(world.model_draw_state(2).unwrap().hidden);
    assert!(
        !world
            .get(world.handle_for_guid(2).unwrap())
            .unwrap()
            .spatial
            .query_visible
    );
    Ok(())
}

#[test]
fn list_keeps_attachment_order_and_skips_other_slots_bones_and_grandchildren() -> Result<()> {
    let high = 0xdead_0000_8765_0000;
    let mut world = NativeObjects::from_saved([
        child(high, 1, SEAT, [0, 0]),
        owner(1),
        child(4, 1, SEAT, [1, 1]),
        child(8, 1, 3, [1, 0]),
        child(5, high, SEAT, [1, 0]),
        child(7, 1, SEAT, [1, 0]),
        child(9, 1, SEAT, [0, 0]),
    ])?;
    world.set_slot_enabled(1, SEAT, false);
    assert_eq!(children(&world, 1, SEAT), [high, 7, 9]);
    assert_eq!(world.slot_occupant(1, SEAT), Some(7));
    assert_eq!(children(&world, high, SEAT), [5]);
    assert_eq!(children(&world, 1, 3), [8]);
    assert!(children(&world, 1, 0).is_empty());
    assert!(children(&world, 0, SEAT).is_empty());
    assert!(children(&world, 1, 12).is_empty());
    assert!(!world.remove_saved_leaf(world.handle_for_guid(1).unwrap()));
    assert!(world.remove_saved_leaf(world.handle_for_guid(7).unwrap()));
    assert_eq!(children(&world, 1, SEAT), [high, 9]);
    assert_eq!(world.slot_occupant(1, SEAT), None);
    Ok(())
}

/// A clip attaches a saved child again just where it was. From then on its link
/// is one of the running game.
#[test]
fn a_repeated_attachment_is_no_loaded_link() -> Result<()> {
    use crate::native_objects::SlotAttachment::*;
    let mut world = NativeObjects::from_saved_with_slots(
        [owner(1), child(2, 1, SEAT, [1, 0]), owner(3)],
        [((1, SEAT), SLOT)],
    )?;
    let known =
        |world: &NativeObjects| (world.loaded_link(2).is_some(), world.attached_since_load(2));
    let local = world
        .get(world.handle_for_guid(2).unwrap())
        .unwrap()
        .transform
        .unwrap();
    assert_eq!(known(&world), (true, false));
    // Without an offset the call writes nothing.
    assert_eq!(
        world.attach_to_slot(2, seat(1), SLOT, true),
        Some(Unchanged)
    );
    assert_eq!(known(&world), (true, false), "nothing written");
    assert_eq!(
        world.attach_with_offset(2, local, SLOT, true),
        Some(Unchanged)
    );
    assert_eq!(known(&world), (false, true), "the same place again");
    assert_eq!(world.attach_to_slot(3, seat(2), SLOT, true), Some(Attached));
    assert!(world.attached_since_load(3));
    Ok(())
}

#[test]
fn detach_releases_only_the_current_holder_and_preserves_descendants() -> Result<()> {
    let mut parent = owner(1);
    parent.transform.as_mut().unwrap().rotation = [0., 1., 0., 0.];
    let mut rider = child(2, 1, SEAT, [1, 0]);
    rider.group_origin = [100., 5., 50.];
    rider.group_heading = 1.;
    let mut world = NativeObjects::from_saved_with_slots(
        [
            parent,
            child(3, 1, SEAT, [1, 0]),
            rider,
            child(4, 2, 9, [0, 0]),
        ],
        [((1, SEAT), SLOT), ((2, 9), SLOT)],
    )?;
    let before = world.saved_world_transform(2).unwrap();
    let nested = world.saved_world_transform(4);
    assert_eq!(world.slot_occupant(1, SEAT), Some(2));
    let revision = world.revision();
    assert_eq!(world.detach_from_parent(2), Some(true));
    assert_ne!(world.revision(), revision);
    assert_eq!(world.saved_world_transform(2), Some(before));
    let state = world.get(world.handle_for_guid(2).unwrap()).unwrap();
    assert_eq!(state.transform, Some(before));
    assert_eq!(state.world_transform(), Some(before));
    assert_eq!(world.saved_world_transform(4), nested);
    assert_eq!(children(&world, 2, 9), [4]);
    assert_eq!(children(&world, 1, SEAT), [3]);
    assert_eq!(world.slot_occupant(1, SEAT), None);
    let revision = world.revision();
    assert_eq!(world.detach_from_parent(2), Some(false));
    assert_eq!(world.detach_from_parent(1), Some(false));
    assert_eq!(world.detach_from_parent(77), Some(false));
    assert_eq!(world.revision(), revision);
    assert_eq!(world.set_saved_position(1, [20., 0., 0.]), Some(true));
    assert_eq!(world.saved_world_transform(2), Some(before));
    assert_eq!(world.saved_world_transform(4), nested);
    assert_eq!(world.set_saved_position(2, [20., 0., 0.]), Some(true));
    assert_ne!(world.saved_world_transform(4), nested);
    Ok(())
}

#[test]
fn detach_without_a_resolved_pose_keeps_the_live_link() -> Result<()> {
    let mut no_transform = owner(3);
    no_transform.transform = None;
    let mut world = NativeObjects::from_saved([owner(1), child(2, 1, SEAT, [1, 0]), no_transform])?;
    let revision = world.revision();
    assert_eq!(world.detach_from_parent(3), Some(false));
    assert_eq!(world.detach_from_parent(2), None);
    assert_eq!(world.revision(), revision);
    assert_eq!(world.slot_occupant(1, SEAT), Some(2));
    assert_eq!(children(&world, 1, SEAT), [2]);
    Ok(())
}

#[test]
fn parent_destruction_releases_bone_and_slot_children_and_resolves_their_subtrees() -> Result<()> {
    let mut world = NativeObjects::from_saved_with_slots(
        [
            owner(1),
            child(2, 1, SEAT, [0, 1]),
            child(3, 2, SEAT, [1, 0]),
            child(4, 1, SEAT, [1, 0]),
        ],
        [((1, SEAT), SLOT), ((2, SEAT), SLOT)],
    )?;
    assert_eq!(world.detach_from_parent(2), None);
    assert!(world.world_pose(3).is_none());
    assert_eq!(world.slot_occupant(1, SEAT), Some(4));
    assert_eq!(world.release_children(1), Some(vec![2, 4]));
    assert_eq!(world.slot_occupant(1, SEAT), None);
    assert_eq!(world.slot_occupant(2, SEAT), Some(3));
    assert!(world.remove_saved_leaf(world.handle_for_guid(1).unwrap()));
    assert_eq!(world.world_pose(2).unwrap().position, [1., 2., 3.]);
    assert_eq!(world.world_pose(4).unwrap().position, [1., 2., 3.]);
    assert_eq!(world.world_pose(3).unwrap().position, [4., 6., 3.]);
    assert_eq!(world.set_saved_position(2, [0.; 3]), Some(true));
    assert_eq!(world.world_pose(3).unwrap().position, [3., 4., 0.]);
    Ok(())
}

#[test]
fn an_effect_is_hidden_while_its_parent_is_faded_out() -> Result<()> {
    use crate::native_objects::appearance::{Appearance, Command};
    let mut world = NativeObjects::from_saved([owner(1)])?;
    world.restore_appearance(1, Appearance::from_catalog(true, true));
    world.insert_dynamic(object(3, None))?;
    world.restore_appearance(3, Appearance::from_catalog(false, true));
    assert!(world.insert_effect(3, Effect::new("fixture".into())));
    let link = NativeTransform {
        position: [0.; 3],
        rotation: [0., 0., 0., 1.],
        parent: Some(NativeParent {
            guid: 1,
            slot_hash: SEAT,
            flags: [0, 0],
        }),
    };
    let frame = NativeSlotFrame {
        matrix: SLOT,
        record: SLOT,
        bone_hash: 0,
        resting_bone_frame: None,
    };
    assert!(world.attach_effect_to_saved_slot(3, link, frame));
    let fade = |world: &mut NativeObjects, target, duration, steps: &[f32]| {
        world.update_appearance(1, Command::Opacity { target, duration });
        let mut hidden = Vec::new();
        for &seconds in steps {
            world.advance_material_blends(seconds);
            hidden.push(world.effect(3).unwrap().hidden);
        }
        hidden
    };
    world.advance_material_blends(0.);
    // The scene looks at the parent when its opacity passes a step, here at
    // 0.25 and at zero, and not at 0.15.
    let out = fade(&mut world, 0., 1., &[0.5, 0.25, 0.1, 0.15]);
    assert_eq!(out, [false, false, false, true]);
    assert_eq!(world.effect(3).unwrap().hide_events(), 1);
    // On the way back it looks at 0.1 and at 0.5.
    let back = fade(&mut world, 1., 1., &[0.1, 0.15, 0.25, 0.5]);
    assert_eq!(back, [true, true, false, false]);
    assert_eq!(fade(&mut world, 0.15, 0., &[0.]), [true]);
    assert!(!world.set_effect_never_hide(3, true).unwrap().hidden);
    assert!(world.set_effect_never_hide(3, false).unwrap().hidden);
    assert_eq!(world.detach_from_parent(3), Some(true));
    world.advance_material_blends(0.);
    assert!(!world.effect(3).unwrap().hidden);
    // A parent that never fades keeps its effects.
    fade(&mut world, 1., 0., &[0.]);
    assert!(world.attach_effect_to_saved_slot(3, link, frame));
    world.advance_material_blends(0.);
    world.set_never_fade(1, true);
    assert_eq!(fade(&mut world, 0., 0., &[0.]), [false]);
    Ok(())
}

#[test]
fn effects_follow_attachment_order_with_no_duplicate_for_an_offset_update() -> Result<()> {
    use crate::native_objects::appearance::Appearance;
    let mut world = NativeObjects::from_saved([owner(1), child(2, 1, SEAT, [1, 0])])?;
    world.restore_appearance(
        1,
        Appearance::from_catalog(true, true).with_saved_visibility(0x810),
    );
    let first = world.insert_dynamic(object(3, None))?;
    let second = world.insert_dynamic(object(4, None))?;
    for guid in [3, 4] {
        world.restore_appearance(guid, Appearance::from_catalog(false, true));
        assert!(world.insert_effect(guid, Effect::new("fixture".into())));
    }
    let mut offset = NativeTransform {
        position: [0.; 3],
        rotation: [0., 0., 0., 1.],
        parent: Some(NativeParent {
            guid: 1,
            slot_hash: SEAT,
            flags: [0, 0],
        }),
    };
    let frame = NativeSlotFrame {
        matrix: SLOT,
        record: SLOT,
        bone_hash: 0,
        resting_bone_frame: None,
    };
    assert!(world.attach_effect_to_saved_slot(4, offset, frame));
    assert!(world.attach_effect_to_saved_slot(3, offset, frame));
    assert!(!world.effect(4).unwrap().hidden);
    assert!(world.set_effect_never_hide(1, true).is_none());
    assert!(world.set_effect_never_hide(3, true).is_some());
    world.advance_material_blends(0.);
    assert!(world.effect(4).unwrap().hidden);
    assert!(!world.effect(3).unwrap().hidden);
    assert_eq!(world.effect(3).unwrap().hide_events(), 0);
    assert!(world.set_effect_never_hide(3, false).unwrap().hidden);
    assert_eq!(world.effect(3).unwrap().hide_events(), 1);
    assert!(!world.set_effect_never_hide(3, true).unwrap().hidden);
    assert!(!world.object_hidden(4));
    assert!(world.set_object_visible(1, true));
    world.advance_material_blends(0.);
    assert!(!world.set_effect_never_hide(3, false).unwrap().hidden);
    assert_eq!(world.effect(3).unwrap().hide_events(), 1);
    assert!(!world.effect(3).unwrap().hidden);
    assert!(!world.effect(4).unwrap().hidden);
    assert!(world.set_object_visible(1, false));
    offset.position[1] = 0.5;
    assert!(!world.attach_effect_to_saved_slot(4, offset, frame));
    assert_eq!(children(&world, 1, SEAT), [2, 4, 3]);
    assert_eq!(world.slot_occupant(1, SEAT), Some(2));
    offset.parent.as_mut().unwrap().slot_hash = 8;
    assert!(world.attach_effect_to_saved_slot(4, offset, frame));
    assert_eq!(children(&world, 1, SEAT), [2, 3]);
    assert_eq!(children(&world, 1, 8), [4]);
    assert!(world.remove_dynamic(first));
    assert_eq!(children(&world, 1, SEAT), [2]);
    let missing_bone = NativeSlotFrame {
        bone_hash: 12,
        ..frame
    };
    assert!(!world.attach_effect_to_saved_slot(4, offset, missing_bone));
    // Nothing shows it without the bone, but its Transform stands on the row.
    assert!(world.world_pose(4).is_none());
    let position = world.transform_pose(4).unwrap().position;
    assert_eq!(world.detach_from_parent(4), Some(true));
    world.advance_material_blends(0.);
    assert!(!world.effect(4).unwrap().hidden);
    assert_eq!(world.world_pose(4).unwrap().position, position);
    assert_eq!(world.get(second).unwrap().transform.unwrap().parent, None);
    assert!(children(&world, 1, 8).is_empty());
    assert_eq!(world.set_saved_position(1, [20., 0., 0.]), Some(true));
    assert_eq!(world.world_pose(4).unwrap().position, position);
    Ok(())
}

#[test]
fn a_body_composes_the_static_frames_of_every_link_above_it() -> Result<()> {
    use crate::native_objects::SlotAttachment::Attached;
    let lift = |up| [[1., 0., 0., 0.], [0., 1., 0., up], [0., 0., 1., 0.]];
    let local = |parent| NativeTransform {
        position: [0.; 3],
        rotation: [0., 0., 0., 1.],
        parent: Some(seat(parent)),
    };
    let mut world = NativeObjects::from_saved([owner(1), owner(2), owner(3), owner(4), owner(5)])?;
    let base = world.body_insertion(1).unwrap().position[1];
    // Two animated joints in one chain, each with its own static frame.
    let mut attach = |child, parent, shown, record| {
        world.attach_with_record(child, local(parent), lift(shown), lift(record), true, false)
    };
    assert_eq!(attach(2, 1, 1., 10.), Some(Attached));
    assert_eq!(attach(3, 2, 1., 100.), Some(Attached));
    assert_eq!(
        world.attach_to_slot(4, seat(3), lift(0.5), true),
        Some(Attached)
    );
    let bodies = |world: &NativeObjects| {
        [2, 3, 4].map(|guid| world.body_insertion(guid).unwrap().position[1] - base)
    };
    assert_eq!(bodies(&world), [10., 110., 110.5]);
    // The shown chain still follows the joints.
    let shown = [2, 3, 4].map(|guid| world.world_pose(guid).unwrap().position[1] - base);
    assert_eq!(shown, [1., 2., 2.5]);
    // Attaching the chain elsewhere re-inserts all of its bodies.
    assert_eq!(
        world.attach_to_slot(1, seat(5), lift(1000.), true),
        Some(Attached)
    );
    assert_eq!(bodies(&world), [1010., 1110., 1110.5]);
    Ok(())
}

/// A steering owner 1 half a turn about Y with child 2 on an animated joint
/// and grandchild 3 in the child's plain slot. The joint shows the child one
/// metre up; its static frame is ten metres up and three forward.
fn turned_holder() -> Result<NativeObjects> {
    located_holder(None)
}

fn located_holder(location: Option<NativeLocation>) -> Result<NativeObjects> {
    use crate::native_objects::SlotAttachment::Attached;
    let lift = |up, forward| [[1., 0., 0., 0.], [0., 1., 0., up], [0., 0., 1., forward]];
    let local = |parent| NativeTransform {
        position: [0.; 3],
        rotation: [0., 0., 0., 1.],
        parent: Some(seat(parent)),
    };
    let mut root = owner(1);
    root.spatial.steering = true;
    let transform = root.transform.as_mut().unwrap();
    transform.position = [20., 0., 30.];
    transform.rotation = [0., 1., 0., 0.];
    let held = |guid| NativeObjectState {
        location,
        ..owner(guid)
    };
    let mut world = NativeObjects::from_saved([root, held(2), held(3)])?;
    assert_eq!(
        world.attach_with_record(2, local(1), lift(1., 0.), lift(10., 3.), true, false),
        Some(Attached)
    );
    assert_eq!(
        world.attach_to_slot(3, seat(2), lift(0.5, 1.), true),
        Some(Attached)
    );
    Ok(world)
}

#[test]
fn a_turned_holder_and_a_route_step_carry_the_static_chain() -> Result<()> {
    let mut world = turned_holder()?;
    let bodies =
        |world: &NativeObjects| [2, 3].map(|id| world.body_insertion(id).unwrap().position);
    assert_eq!(bodies(&world), [[20., 10., 27.], [20., 10.5, 26.]]);
    assert_eq!(
        world.set_route_pose(1, [40., 0., 30.], [0., 0., 0., 1.], |_, _| None),
        Some(true)
    );
    assert_eq!(bodies(&world), [[40., 10., 33.], [40., 10.5, 34.]]);
    assert_eq!(world.world_pose(2).unwrap().position, [40., 1., 30.]);
    Ok(())
}

#[test]
fn a_route_step_locates_what_a_joint_carries_at_its_static_pose() -> Result<()> {
    let place = NativeLocation {
        flags: 0,
        x: 0.,
        z: 0.,
        level: 0,
    };
    let mut world = located_holder(Some(place))?;
    let locate = |object: &NativeObjectState, [x, _, z]: [f32; 3]| {
        let location = object.location?;
        Some((object.group, NativeLocation { x, z, ..location }))
    };
    assert_eq!(
        world.set_route_pose(1, [40., 0., 30.], [0., 0., 0., 1.], locate),
        Some(true)
    );
    for (id, z) in [(2, 33.), (3, 34.)] {
        let object = world.get(world.handle_for_guid(id).unwrap()).unwrap();
        let location = object.location.unwrap();
        assert_eq!((location.x, location.z), (40., z));
    }
    Ok(())
}

/// The first joint frame of a saved link leaves the saved frame to the body.
#[test]
fn a_joint_frame_of_a_saved_link_moves_only_the_shown_pose() -> Result<()> {
    let slot = |height| [[1., 0., 0., 0.], [0., 1., 0., height], [0., 0., 1., 0.]];
    let objects = [owner(1), child(2, 1, SEAT, [0, 1])];
    let mut world = NativeObjects::from_saved_with_links(objects, [((1, SEAT, true), slot(5.))])?;
    let link = child(2, 1, SEAT, [0, 1]).transform.unwrap().parent.unwrap();
    let body = world.transform_pose(2).unwrap().position;
    for height in [6., 7.] {
        let before = world.revision();
        assert_eq!(world.update_slot_frame(2, link, slot(height)), Some(true));
        // Only the first sample, which also records the saved frame, tells
        // the readers of the Transform.
        assert_eq!(world.revision() != before, height == 6.);
        let shown = world.world_pose(2).unwrap().position;
        assert_eq!(shown, [body[0], body[1] + height - 5., body[2]]);
        assert_eq!(world.transform_pose(2).unwrap().position, body);
    }
    Ok(())
}

#[test]
fn transform_edits_read_and_write_the_static_pose() -> Result<()> {
    let mut world = turned_holder()?;
    // Every reader of the Transform sees the static pose, not the shown one.
    assert_eq!(
        world.saved_world_transform(2).unwrap().position,
        [20., 10., 27.]
    );
    assert_eq!(world.transform_pose(3).unwrap().position, [20., 10.5, 26.]);
    assert_eq!(world.world_pose(2).unwrap().position, [20., 1., 30.]);
    // A contour drawn around the static pose is stored around the origin.
    let private = crate::native_objects::DynamicFootprintKind::Private;
    let contour = [[20., 0., 27.], [21., 0., 27.], [20., 0., 28.]];
    assert!(world.add_dynamic_footprint(2, private, &contour, None));
    let stored = &world.dynamic_footprint(2, true).unwrap().points;
    assert!(stored[0].iter().all(|x| x.abs() < 1e-5), "{stored:?}");
    let (mut local, frame) = world.edit_frame(2).unwrap();
    assert_eq!(frame.unwrap().position, [20., 10., 27.]);
    local.position = [1., 0., 0.];
    world.write_edit_pose(2, local).unwrap();
    assert_eq!(
        world.body_insertion(2).unwrap().position,
        frame.unwrap().compose_child(local).position
    );
    Ok(())
}

#[test]
fn a_detached_joint_child_stands_at_its_static_pose() -> Result<()> {
    let mut world = turned_holder()?;
    assert_eq!(world.detach_from_parent(2), Some(true));
    for pose in [
        world.world_pose(2).unwrap().position,
        world.body_insertion(2).unwrap().position,
    ] {
        assert_eq!(pose, [20., 10., 27.]);
    }
    assert_eq!(world.body_insertion(3).unwrap().position, [20., 10.5, 26.]);
    Ok(())
}

#[test]
fn a_non_finite_static_frame_is_rejected() -> Result<()> {
    let mut world = NativeObjects::from_saved([owner(1), owner(2)])?;
    let local = NativeTransform {
        position: [0.; 3],
        rotation: [0., 0., 0., 1.],
        parent: Some(seat(1)),
    };
    let mut record = SLOT;
    record[1][3] = f32::NAN;
    assert_eq!(
        world.attach_with_record(2, local, SLOT, record, true, false),
        None
    );
    assert_eq!(world.slot_occupant(1, SEAT), None);
    Ok(())
}

#[test]
fn a_saved_bone_link_uses_the_frame_of_its_bone() -> Result<()> {
    let slot = |height| [[1., 0., 0., 0.], [0., 1., 0., height], [0., 0., 1., 0.]];
    let objects = [
        owner(1),
        child(2, 1, SEAT, [0, 1]),
        child(3, 1, SEAT, [1, 0]),
        child(4, 1, SEAT + 1, [0, 1]),
    ];
    // A bone and a slot may share the hash. Bone SEAT + 1 is absent.
    let frames = [((1, SEAT, true), slot(5.)), ((1, SEAT, false), slot(2.))];
    let mut world = NativeObjects::from_saved_with_links(objects, frames)?;
    let lifts = [2, 3, 4].map(|id| {
        let base = world.world_pose(1).unwrap().position[1] + 2.;
        world.world_pose(id).map(|pose| pose.position[1] - base)
    });
    assert_eq!(lifts, [Some(5.), Some(2.), None]);
    assert_eq!(world.detach_from_parent(2), Some(true));
    Ok(())
}
