//! The packed matrix has four rows. Only the XYZ part of each row
//! contributes to the rigid Transform.

use super::{pose_changed, record_unimplemented_in, reindex, Reader, READERS};
use oh_world::native_objects::{rotate_vector, slot_rotation, NativeTransform};

enum Edit {
    Matrix(NativeTransform),
    Rotation([f32; 4]),
    Position([f32; 3]),
}

fn matrix(bytes: [u8; 64]) -> NativeTransform {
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
        Edit::Matrix(pose) => {
            local = relative(pose);
            local.parent = old.parent;
            if let Some(at) = &mut location {
                at.flags &= !0x80
            }
            matrix_changes(old, local)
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
            let current = world.world_pose(guid)?.position;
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
    let before = world.spatial_transform(guid);
    if changed {
        world.write_edit_pose(guid, local)?
    }
    if let Some(at) = location {
        world.set_placement(guid, group, at)?
    }
    if changed {
        let after = world.spatial_transform(guid);
        let position = world.world_pose(guid)?.position;
        if before != after {
            reindex(reader, guid)
        }
        pose_changed(reader, guid);
        reader
            .sounds
            .place_owner(guid, crate::object_audio::audio_position(position));
    }
    Some(())
}

pub(crate) fn set_object_transform(guid: u64, bytes: [u8; 64]) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    if apply(reader, guid, Edit::Matrix(matrix(bytes))).is_none() {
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
