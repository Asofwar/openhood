//! The packed matrix has four rows. Only the XYZ part of each row
//! contributes to the rigid Transform.

use super::{pose_changed, reindex_moved, subtree_insertions, Reader, READERS};
use crate::saved_native_reader::record_unimplemented_in;
use oh_world::native_objects::{rotate_vector, slot_rotation, NativeTransform};

enum Edit {
    Matrix(NativeTransform),
    Level(NativeTransform),
    /// The object keeps its point, lot, level and room.
    Height(f32),
    Rotation([f32; 4]),
    Position([f32; 3]),
}

pub(in crate::saved_native_reader) fn matrix(bytes: [u8; 64]) -> NativeTransform {
    let row = |i: usize| {
        std::array::from_fn(|axis| {
            let start = i * 16 + axis * 4;
            f32::from_le_bytes(std::array::from_fn(|j| bytes[start + j]))
        })
    };
    NativeTransform {
        position: row(3),
        rotation: slot_rotation(row(0), row(1), row(2)),
        parent: None,
    }
}

fn inverse(frame: NativeTransform) -> Option<NativeTransform> {
    let [x, y, z, w] = frame.rotation;
    let square = ((w * w + y * y) + z * z) + x * x;
    if square == 0. || !square.is_finite() {
        return None;
    }
    let scale = crate::estimates::reciprocal(square);
    let rotation = [-x * scale, -y * scale, -z * scale, w * scale];
    let position = rotate_vector(rotation, frame.position).map(|n| -n);
    Some(NativeTransform {
        rotation,
        position,
        parent: None,
    })
}

/// The local pose that puts an attached object at a world pose, or `None`
/// when it changes no component beyond the tolerance of the setter.
pub(in crate::saved_native_reader) fn relative_change(
    old: NativeTransform,
    frame: NativeTransform,
    pose: NativeTransform,
) -> Option<Option<NativeTransform>> {
    let mut local = inverse(frame)?.compose_child(pose);
    local.parent = old.parent;
    let known = local.position.iter().chain(&local.rotation);
    if !known.into_iter().all(|v| v.is_finite()) {
        return None;
    }
    Some(matrix_changes(old, local).then_some(local))
}

fn matrix_changes(old: NativeTransform, next: NativeTransform) -> bool {
    let fields = |t: NativeTransform| t.rotation.into_iter().chain(t.position);
    fields(old)
        .zip(fields(next))
        .any(|(a, b)| (a - b).abs() > 1. / 65536.)
}

fn apply(reader: &mut Reader, guid: u64, edit: Edit) -> Option<()> {
    let world = &mut reader.world;
    let Some(handle) = world.handle_for_guid(guid) else {
        return Some(());
    };
    let state = world.get(handle)?;
    if state.transform.is_none() {
        return Some(());
    }
    let group = state.group;
    let mut location = state.location;
    if let Some(value) = location {
        if !value.x.is_finite() || !value.z.is_finite() {
            return None;
        }
    }
    let (old, reference) = world.edit_frame(guid)?;
    let parent = if let Some(frame) = reference {
        Some(inverse(frame)?)
    } else {
        None
    };
    let relative = |pose| parent.map_or(pose, |frame| frame.compose_child(pose));
    let mut local = old;
    let changed = match edit {
        Edit::Matrix(pose) | Edit::Level(pose) => {
            local = relative(pose);
            local.parent = old.parent;
            if let (Edit::Matrix(_), Some(at)) = (&edit, &mut location) {
                at.flags &= !0x80
            }
            matrix_changes(old, local)
        }
        Edit::Height(y) => {
            local.position[1] = y;
            old.position != local.position
        }
        Edit::Rotation(rotation) => {
            local.rotation = relative(NativeTransform {
                position: [0.; 3],
                rotation,
                parent: None,
            })
            .rotation;
            if let Some(at) = &mut location {
                at.flags |= 0x10
            }
            old.rotation_changes(local.rotation)
        }
        Edit::Position(position) => {
            // The detached setter has a separate manager and room update.
            let current = world.transform_pose(guid)?.position;
            local.position = relative(NativeTransform {
                position,
                rotation: [0., 0., 0., 1.],
                parent: None,
            })
            .position;
            if let Some(at) = &mut location {
                if current != position {
                    at.flags &= !0x80
                }
            }
            old.translated_position(local.position) != old.position
        }
    };
    if !local
        .position
        .into_iter()
        .chain(local.rotation)
        .all(f32::is_finite)
    {
        return None;
    }
    // The Location of an attached object is that of its root.
    let keeps_place = matches!(edit, Edit::Height(_));
    let moved = changed && !keeps_place && reference.is_none() && old.position != local.position;
    let before = subtree_insertions(reader, guid);
    let bases = super::child_bases(reader, guid);
    let world = &mut reader.world;
    let pose = world.transform_pose(guid);
    if changed {
        world.write_edit_pose(guid, local)?
    }
    if let Some(at) = location {
        world.set_placement(guid, group, at)?
    }
    if !matches!(edit, Edit::Height(_) | Edit::Level(_)) {
        reader.list_again(guid);
    }
    if changed {
        let position = reader.world.world_pose(guid)?.position;
        if moved && location.is_some() {
            update_location(reader, guid);
        } else if reference.is_some() {
            crate::saved_native_reader::slot_links::follow_holder(reader, guid);
        } else {
            super::place_children(reader, guid);
        }
        reindex_moved(reader, before);
        pose_changed(reader, guid, pose, false);
        super::register_again(reader, bases);
        reader
            .sounds
            .place_owner(guid, crate::object_audio::audio_position(position));
    }
    Some(())
}

/// Without a mounted save there are no lots to ask.
fn update_location(reader: &mut Reader, guid: u64) {
    let mounted = crate::save_resource_scope::active_package();
    if reader.routing.is_none() || matches!(mounted, Ok(None)) {
        return;
    }
    match super::relocate(reader, guid) {
        Ok(Some(placed)) => reader.locations.insert(guid, placed),
        Ok(None) => {
            reader.locations.remove(&guid);
        }
        Err((entry, check)) => {
            crate::saved_native_reader::refuse_place_in(reader, entry, guid, &check);
            return;
        }
    }
    super::place_children(reader, guid);
}

fn levelled(pose: NativeTransform) -> Option<NativeTransform> {
    let up = rotate_vector(pose.rotation, [0., 1., 0.]);
    let [mut x, _, mut z] = rotate_vector(pose.rotation, [0., 0., 1.]);
    if up[1] < 0. {
        x = -x;
        z = -z;
    }
    let normalized = |x: f32, z: f32| {
        let r = crate::estimates::inverse_sqrt(z * z + x * x, 2);
        [x * r, 0., z * r]
    };
    let forward = normalized(x, z);
    let right = normalized(forward[2], -forward[0]);
    let rotation = slot_rotation(right, [0., 1., 0.], forward);
    rotation
        .iter()
        .all(|v| v.is_finite())
        .then_some(NativeTransform { rotation, ..pose })
}

pub(in crate::saved_native_reader) fn level_pose(reader: &mut Reader, guid: u64) -> Option<()> {
    let (old, reference) = reader.world.edit_frame(guid)?;
    let current = reference.map_or(old, |frame| frame.compose_child(old));
    apply(reader, guid, Edit::Level(levelled(current)?))
}

pub(in crate::saved_native_reader) fn place_pose(
    reader: &mut Reader,
    guid: u64,
    pose: NativeTransform,
) -> Option<()> {
    apply(reader, guid, Edit::Matrix(pose))
}

/// Takes an object along a step seen from where it stands. One that has no
/// place stays without it.
pub(in crate::saved_native_reader) fn carry(
    reader: &mut Reader,
    guid: u64,
    step: NativeTransform,
) -> Option<()> {
    let Some((old, reference)) = reader.world.edit_frame(guid) else {
        return Some(());
    };
    let current = reference.map_or(old, |frame| frame.compose_child(old));
    let mut pose = current.compose_child(step);
    // The turn comes on top of the present one, not under it.
    pose.rotation = NativeTransform {
        position: [0.; 3],
        ..step
    }
    .compose_child(current)
    .rotation;
    let square: f32 = pose.rotation.iter().map(|v| v * v).sum();
    let scale = crate::estimates::inverse_sqrt(square, 2);
    pose.rotation = pose.rotation.map(|v| v * scale);
    place_pose(reader, guid, pose)
}

/// Lifts or lowers an object that hangs on nothing.
pub(in crate::saved_native_reader) fn set_height(
    reader: &mut Reader,
    guid: u64,
    y: f32,
) -> Option<()> {
    apply(reader, guid, Edit::Height(y))
}

pub(crate) fn set_object_transform(guid: u64, bytes: [u8; 64]) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    if place_pose(reader, guid, matrix(bytes)).is_none() {
        record_unimplemented_in(reader, "Objects_SetTransform");
    }
}

pub(super) fn rotate(guid: u64, rotation: Option<[f32; 4]>, entry: &'static str) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    if reader
        .world
        .handle_for_guid(guid)
        .and_then(|h| reader.world.get(h)?.transform)
        .is_none()
    {
        return;
    }
    if rotation
        .and_then(|q| apply(reader, guid, Edit::Rotation(q)))
        .is_none()
    {
        record_unimplemented_in(reader, entry);
    }
}

pub(super) fn position(reader: &mut Reader, guid: u64, point: [f32; 3]) -> Option<()> {
    apply(reader, guid, Edit::Position(point))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inverted_basis_levels_with_reversed_facing_and_unchanged_position() {
        let pose = NativeTransform {
            position: [7., 2., 9.],
            rotation: [1., 0., 0., 0.],
            parent: None,
        };
        let result = levelled(pose).unwrap();
        assert_eq!(result.position, pose.position);
        assert!((result.rotation[3] - 1.).abs() < 1.0e-5);
        assert_eq!(rotate_vector(result.rotation, [0., 0., 1.]), [0., 0., 1.]);
    }

    #[test]
    fn matrix_tolerance_tests_each_component_and_keeps_the_quaternion_sign() {
        let a = NativeTransform {
            position: [0.; 3],
            rotation: [0., 0., 0., 1.],
            parent: None,
        };
        let mut b = a;
        b.position = [1. / 65536.; 3];
        b.rotation[0] = 1. / 65536.;
        assert!(!matrix_changes(a, b));
        b.rotation[3] = -1.;
        assert!(matrix_changes(a, b));
        b.rotation = [0., 0., 0., -1.];
        assert!(!a.rotation_changes(b.rotation));
    }
}
