//! Self-contained RCOL geometry for a frozen pose in the current travel database.
use oh_dbpf::Tgi;
use oh_formats::types;
use std::ffi::c_void;

use crate::{
    photo_capture, photo_resource, save_resource_scope, saved_native_reader, sim_models, tasks,
};

const GROUP: u32 = 0x02c3_bdf7;
const KINDS: [u32; 5] = [
    types::MODL,
    types::MLOD,
    0x01d0_e723,
    0x01d0_e6fb,
    0x01d0_e70f,
];

#[derive(Clone, Copy, Debug)]
pub(crate) struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
}

pub(crate) fn is_sculpture(key: &Tgi) -> bool {
    key.type_id == types::MODL && key.group == GROUP
}

pub(crate) fn delete(key: Tgi) {
    if is_sculpture(&key) && save_resource_scope::delete_photo(&key) {
        saved_native_reader::scene_media::forget_mesh(key);
    }
}

pub(crate) fn capture(guid: u64, callback: *mut c_void) {
    let caller = tasks::oh_task_current();
    if caller == 0 || callback.is_null() {
        return;
    }
    let owner = save_resource_scope::active_package().ok().flatten();
    let pose = saved_native_reader::sculpture_pose(guid);
    let Some(result) = tasks::external(|| {
        let node = pose?;
        let sim_models::State::Built(model) = node.state else {
            return None;
        };
        crate::thumbnail_manager::statue::capture(
            &model,
            node.rig,
            &node.samples,
            &node.rotations,
            &node.translations,
        )
    }) else {
        return;
    };
    let key = owner.zip(result).and_then(|(owner, bytes)| {
        let key = Tgi {
            type_id: types::MODL,
            group: GROUP,
            instance: photo_resource::counter().ok()?,
        };
        save_resource_scope::add_photo(&owner, key, bytes).ok()
    });
    let invalid = Tgi {
        type_id: 0,
        group: 0,
        instance: 0,
    };
    if !photo_capture::deliver_key(callback, caller, key.unwrap_or(invalid)) {
        if let Some(key) = key {
            delete(key);
        }
        saved_native_reader::record_unimplemented("World_CaptureMeshForSculpture");
    }
}

fn words(target: &mut Vec<u8>, values: &[u32]) {
    target.extend(values.iter().flat_map(|n| n.to_le_bytes()));
}

fn tagged(tag: &[u8; 4], values: &[u32]) -> Vec<u8> {
    let mut bytes = tag.to_vec();
    words(&mut bytes, values);
    bytes
}

/// All geometry is local. Two public chunks share one identity and the
/// remaining three chunks are private streams addressed by one-based references.
pub(crate) fn encode(vertices: &[Vertex], indices: &[u32]) -> Option<Vec<u8>> {
    if vertices.is_empty()
        || indices.is_empty()
        || indices.len() % 3 != 0
        || indices.iter().any(|&i| i as usize >= vertices.len())
    {
        return None;
    }
    let count = u32::try_from(vertices.len()).ok()?;
    let triangles = u32::try_from(indices.len() / 3).ok()?;
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    let mut vertex = tagged(b"VBUF", &[0x101, 0, 0]);
    vertex
        .try_reserve_exact(vertices.len().checked_mul(32)?)
        .ok()?;
    for v in vertices {
        for i in 0..3 {
            min[i] = min[i].min(v.position[i]);
            max[i] = max[i].max(v.position[i]);
        }
        for value in v.position.into_iter().chain(v.normal).chain(v.uv) {
            if !value.is_finite() {
                return None;
            }
            vertex.extend(value.to_le_bytes());
        }
    }
    let wide = count > 0x10000;
    let mut index = tagged(b"IBUF", &[2, if wide { 2 } else { 0 }, 0]);
    index
        .try_reserve_exact(indices.len().checked_mul(if wide { 4 } else { 2 })?)
        .ok()?;
    if wide {
        words(&mut index, indices)
    } else {
        index.extend(indices.iter().flat_map(|&v| (v as u16).to_le_bytes()));
    }
    let bounds = || min.into_iter().chain(max).flat_map(f32::to_le_bytes);
    let mut model = tagged(b"MODL", &[0x102, 1]);
    model.extend(bounds());
    words(
        &mut model,
        &[0, 0, 0, 2, 0, 0, min[2].to_bits(), max[2].to_bits()],
    );
    let mut lod = tagged(b"MLOD", &[0x201, 1, 88]);
    // The sculpture shader is selected per object after publication.
    words(
        &mut lod,
        &[
            0,
            0,
            0x1000_0001,
            0x1000_0002,
            0x1000_0003,
            3,
            0,
            0,
            0,
            0,
            count,
            triangles,
        ],
    );
    lod.extend(bounds());
    words(&mut lod, &[0; 4]);
    let mut format = tagged(b"VRTF", &[2, 32, 3, 0]);
    format.extend([0, 0, 2, 0, 1, 0, 2, 12, 2, 0, 1, 24]);
    let chunks = [model, lod, format, vertex, index];
    let mut result = Vec::new();
    words(&mut result, &[3, 2, 0, 0, KINDS.len() as u32]);
    for kind in KINDS {
        words(&mut result, &[0, 0, kind, GROUP]);
    }
    let mut offset = u32::try_from(result.len() + 8 * chunks.len()).ok()?;
    for chunk in &chunks {
        let size = u32::try_from(chunk.len()).ok()?;
        words(&mut result, &[offset, size]);
        offset = offset.checked_add(size)?;
    }
    result
        .try_reserve_exact((offset as usize).checked_sub(result.len())?)
        .ok()?;
    for chunk in chunks {
        result.extend(chunk);
    }
    Some(result)
}

/// Fill the ITG directory after reservation, leaving geometry references unchanged.
pub(crate) fn identify(bytes: &mut [u8], key: Tgi) -> bool {
    if !is_sculpture(&key) || key.instance == 0 {
        return false;
    }
    let Ok(graph) = oh_formats::rcol::parse(bytes) else {
        return false;
    };
    if graph.chunks.len() != KINDS.len()
        || graph
            .chunks
            .iter()
            .zip(KINDS)
            .any(|(block, kind)| block.tgi.type_id != kind)
    {
        return false;
    }
    for entry in bytes[20..20 + KINDS.len() * 16].chunks_exact_mut(16) {
        entry[..8].copy_from_slice(&key.instance.to_le_bytes());
        entry[12..].copy_from_slice(&key.group.to_le_bytes());
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn posed_geometry_round_trips_through_the_normal_model_reader() {
        let points = [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]];
        let verts = points.map(|position| Vertex {
            position,
            normal: [0., 0., 1.],
            uv: [position[0], position[1]],
        });
        let mut data = encode(&verts, &[0, 1, 2]).unwrap();
        let key = Tgi {
            type_id: types::MODL,
            group: GROUP,
            instance: 1 << 52,
        };
        assert!(identify(&mut data, key));
        let graph = oh_formats::rcol::parse(&data).unwrap();
        assert_eq!(graph.chunks[0].tgi, key);
        let lod = graph.lods().unwrap().remove(0);
        assert!(!lod.is_external());
        let mesh = graph.decode_lod(&lod, |_| None::<Vec<u8>>).unwrap();
        assert_eq!(mesh.positions, points);
        assert_eq!(mesh.indices, [0, 1, 2]);
        assert_eq!(mesh.normals, [[0., 0., 1.]; 3]);
        assert_eq!(mesh.uvs, verts.map(|v| v.uv));
        assert!(encode(&verts, &[0, 1, 3]).is_none());
        assert!(encode(&verts, &[0, 1]).is_none());
    }
}
