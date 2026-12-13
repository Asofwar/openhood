//! Script object motion and the independent Location and Physics updates.

#[cfg(native_stubs)]
use super::{
    detach_in_world_group, manager_for_position, record_unimplemented_in, NativeLocation, Reader,
    SavedPlacedLocation, READERS,
};

fn facing([x, y, z]: [f32; 3]) -> Option<[f32; 4]> {
    use crate::route_search::radial::normalize;
    use oh_world::native_objects::slot_rotation;

    fn cross([x, y, z]: [f32; 3], [a, b, c]: [f32; 3]) -> [f32; 3] {
        [y * c - z * b, z * a - x * c, x * b - y * a]
    }

    let [x, y, z, _] = normalize([x, y, z, x]);
    let forward = [x, y, z];
    let [x, y, z] = cross([0., 1., 0.], forward);
    let [x, y, z, _] = normalize([x, y, z, x]);
    let right = [x, y, z];
    let up = cross(forward, right);
    let rotation = slot_rotation(right, up, forward);
    rotation.into_iter().all(f32::is_finite).then_some(rotation)
}

/// Spatial queries traverse each node from the newest insertion to the oldest.
#[cfg(native_stubs)]
pub(super) fn reindex(reader: &mut Reader, guid: u64) {
    if let Some(index) = reader.spatial_guids.iter().position(|&id| id == guid) {
        reader.spatial_guids.remove(index);
        reader.spatial_guids.push(guid);
    }
}

#[cfg(native_stubs)]
fn pose_changed(reader: &mut Reader, guid: u64) {
    reader.query_revision = reader.query_revision.wrapping_add(1);
    if let Some(routing) = reader.routing.as_mut().filter(|r| r.has_owner(guid)) {
        routing.mark_shapes_stale(guid);
    }
}

#[cfg(native_stubs)]
pub(crate) fn set_object_forward(guid: u64, direction: [f32; 3]) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    let Some(handle) = reader.world.handle_for_guid(guid) else {
        return;
    };
    let Some(state) = reader.world.get(handle) else {
        return;
    };
    if state.transform.is_none() {
        return;
    }
    let has_location = state.location.is_some();
    let applied = facing(direction).and_then(|rotation| {
        if reader.dynamic.contains_key(&guid) {
            let changed = reader.world.set_dynamic_rotation(handle, rotation)?;
            if has_location {
                reader.world.set_dynamic_location_flags(handle, 0x10);
            }
            return Some(changed);
        }
        reader.world.set_saved_rotation(guid, rotation)
    });
    match applied {
        Some(true) => {
            reindex(reader, guid);
            pose_changed(reader, guid);
        }
        Some(false) => {}
        None => record_unimplemented_in(reader, "Objects_SetForward"),
    }
}

#[cfg(native_stubs)]
pub(super) fn saved_position(
    reader: &mut Reader,
    guid: u64,
    handle: u32,
    requested: [f32; 3],
) -> Option<()> {
    let state = reader.world.get(handle)?;
    if state.transform.is_none() {
        return Some(());
    }
    if !requested.into_iter().all(f32::is_finite) {
        return None;
    }
    let current = state.world_transform()?;
    let position = current.translated_position(requested);
    let moved = current.position != position;
    let sim = state.spatial.sim;
    let location = state.location;
    if !moved && sim {
        reader.world.set_saved_position(guid, requested)?;
        return Some(());
    }

    let global = reader.global_object_group;
    let destination = manager_for_position(
        global,
        &reader.lot_ids,
        reader.routing.as_ref(),
        0,
        position,
    )?;
    let resolved = reader.locations.get(&guid);
    let known_outside = resolved.is_some_and(|p| p.lot == 0);
    let placed = resolved.filter(|p| p.lot != 0);
    let on_lot = placed.is_some();
    let existing = placed.map_or(global, |p| p.lot);
    // A Sim's Location follows the transform event. It can stand on a lot
    // while its manager remains the global one.
    if !sim {
        if destination != existing {
            return None;
        }
        // Equal XYZ skip the Transform write, but Location still selects a
        // manager. An unplaced inventory item already has the off-lot local
        // coordinates, level and flags. Only its lot ID and membership change.
        if destination == global
            && current.position == requested
            && !state.spatial.steering
            && location.is_some_and(super::unplaced_location)
            && !reader
                .world
                .children(guid)
                .any(|child| child.location.is_some())
            && super::lot_roster::return_to_global(reader, guid)
        {
            return Some(());
        }
        if destination == global && !detach_in_world_group(reader, guid) {
            return None;
        }
    }

    let update = if moved {
        match location {
            Some(location) => Some(location_at(
                location,
                destination,
                global,
                position,
                on_lot,
            )?),
            None => None,
        }
    } else {
        None
    };
    let before = reader.world.saved_spatial_transform(guid);
    if !reader.world.set_saved_position(guid, requested)? {
        return Some(());
    }
    if let Some((location, placed)) = update {
        reader.world.set_saved_location(guid, location)?;
        // An off-lot to off-lot move can preserve a finite saved level.
        // Keep the resolved zero lot, as route movement does, even when the
        // raw Location alone cannot distinguish it from an unloaded lot.
        if let Some(placed) = placed.or_else(|| {
            (sim || known_outside).then(|| SavedPlacedLocation::outside(location.level))
        }) {
            reader.locations.insert(guid, placed);
        } else {
            reader.locations.remove(&guid);
        }
    }
    if reader.world.saved_spatial_transform(guid) != before {
        reindex(reader, guid);
    }
    pose_changed(reader, guid);
    reader
        .sounds
        .place_owner(guid, crate::object_audio::audio_position(position));
    Some(())
}

#[cfg(native_stubs)]
fn location_at(
    mut location: NativeLocation,
    destination: u64,
    global: u64,
    position: [f32; 3],
    on_lot: bool,
) -> Option<(NativeLocation, Option<SavedPlacedLocation>)> {
    location.flags &= !0x80;
    if destination == global {
        if on_lot {
            location.flags &= !0x3000;
            location.x = 0.;
            location.z = 0.;
            location.level = i32::MAX;
        }
        return Some((location, None));
    }
    let package = crate::save_resource_scope::active_package().ok()??;
    let (local, level, room) =
        crate::save_handles::object_location_on_lot(&package, destination, position).ok()?;
    [location.x, location.z] = local;
    location.level = level;
    location.flags &= !2;
    Some((
        location,
        Some(SavedPlacedLocation {
            lot: destination,
            level,
            room: Some(room),
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::facing;
    use oh_world::native_objects::rotate_vector;

    #[test]
    fn facing_uses_world_up_and_preserves_pitch() {
        for input in [
            [0., 0., 5.],
            [1., 0., 0.],
            [0., 0., -2.],
            [-3., 4., 0.],
            [4., -3., -5.],
        ] {
            let q = facing(input).unwrap();
            let axis = rotate_vector(q, [0., 0., 1.]);
            let length = input.into_iter().map(|v| v * v).sum::<f32>().sqrt();
            for (actual, source) in axis.into_iter().zip(input) {
                assert!((actual - source / length).abs() < 1.0e-6);
            }
            assert!(rotate_vector(q, [1., 0., 0.])[1].abs() < 1.0e-6);
        }
        assert!(facing([0.; 3]).is_none());
        assert!(facing([0., 1., 0.]).is_none());
        assert!(facing([f32::NAN, 0., 1.]).is_none());
    }

    #[cfg(native_stubs)]
    #[test]
    fn leaving_a_lot_clears_local_state_and_preserves_other_flags() {
        use super::NativeLocation;
        let old = NativeLocation {
            flags: 0x3090,
            x: 1.,
            z: 2.,
            level: 3,
        };
        let (location, placed) = super::location_at(old, 23, 23, [3., 2., 1.], true).unwrap();
        assert_eq!(
            location,
            NativeLocation {
                flags: 0x10,
                x: 0.,
                z: 0.,
                level: i32::MAX
            }
        );
        assert_eq!(placed, None);
    }

    #[cfg(native_stubs)]
    #[test]
    fn saved_motion_updates_location_spatial_order_and_cached_queries() -> anyhow::Result<()> {
        use super::super::*;
        use oh_world::native_objects::NativeSpatialComponents;
        let _guard = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let old = [3., 2., 3.];
        let new = [9., 2., 9.];
        let sim = |guid, position| NativeObjectState {
            guid,
            group: 23,
            group_origin: [0.; 3],
            group_heading: 0.,
            destination_frame: Some(Default::default()),
            spatial: NativeSpatialComponents {
                sim: true,
                physics_visible_for_los: Some(true),
                query_visible: true,
                ..Default::default()
            },
            lighting_dimmer: None,
            sacs: false,
            audio: false,
            catalog: None,
            preset: None,
            visual: None,
            slot_resource: None,
            managed_record: Some(guid as u32),
            transform: Some(NativeTransform {
                position,
                rotation: [0., 0., 0., 1.],
                parent: None,
            }),
            location: Some(NativeLocation {
                flags: 0x80,
                x: 0.,
                z: 0.,
                level: i32::MAX,
            }),
        };
        let world = NativeObjects::from_saved([sim(1, old), sim(2, new)])?;
        let mounted = SavedNativeReader::mount(
            world,
            [],
            Vec::new(),
            23,
            Vec::new(),
            HashMap::new(),
            Some(crate::saved_world_routing::routing_fixture(0, false)),
        )?;
        assert!(begin_initialization(mounted.handle));
        assert!(begin_pending_adds(mounted.handle));
        assert_eq!(set_human_spatial(1), 1);
        assert_eq!(set_human_spatial(2), 1);
        let nearby = |point| {
            QueryCandidates::from_reader(|reader, candidates| {
                range_candidates_cached(reader, point, 0.25, candidates);
            })
            .unwrap()
            .confirmed
        };
        assert_eq!(nearby(old), [1]);
        assert_eq!(nearby(new), [2]);
        assert_eq!(object_display_position(1), old);
        set_object_position(1, new);
        assert_eq!(object_position(1), new);
        assert_eq!(object_display_position(1), new);
        assert!(nearby(old).is_empty());
        assert_eq!(nearby(new), [1, 2]);
        set_object_forward(2, [10., 0., 0.]);
        assert_eq!(nearby(new), [2, 1]);
        set_object_forward(1, [0., 0., 1.]);
        assert_eq!(nearby(new), [2, 1]);
        assert_eq!(object_manager_id(1), 23);
        assert_eq!(object_location(1), Some((0, i32::MAX, -1)));
        assert_eq!(with_object(1, |s| s.location.unwrap().flags), Some(0x10));
        assert!((object_forward(2)[0] - 1.).abs() < 1.0e-6);
        remove_object_from_manager(1);
        assert_eq!(destroy_saved(1)?, Some(true));
        assert_eq!(destroy_saved(1)?, None);
        assert_eq!(object_display_position(1), [0.; 3]);
        assert_eq!(nearby(new), [2]);
        assert!(mounted.unsupported_calls()?.is_empty());
        Ok(())
    }
}
