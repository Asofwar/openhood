//! Snapshot the builder's arrays before the visitor returns. Only owned
//! vectors cross the scene channel. Reborrow them on the render thread.
use super::{abi, model, Vfs};
use abi::{SimDeltaV1, SimKeyV1, SimMeshV1, SimModelV2};
use anyhow::Result;

struct Part {
    part: SimKeyV1,
    category: u32,
    shader: u32,
    diffuse: SimKeyV1,
    overlay: SimKeyV1,
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    uv: Vec<[f32; 2]>,
    indices: Vec<u32>,
    palette: Vec<u32>,
    joints: Vec<[u8; 4]>,
    weights: Vec<[f32; 4]>,
}

pub(in crate::saved_scene) struct Packed {
    rig: SimKeyV1,
    outfit: SimKeyV1,
    outfit_bytes: Vec<u8>,
    deltas: Vec<SimDeltaV1>,
    parts: Vec<Part>,
}

impl Packed {
    /// # Safety
    /// All nested arrays are immutable and remain borrowed for this call.
    pub(in crate::saved_scene) unsafe fn capture(data: &SimModelV2) -> Result<Self> {
        // SAFETY: Each array comes from the same native model visitor.
        unsafe {
            let mut parts = Vec::new();
            for m in model::slice(&data.meshes)? {
                parts.push(Part {
                    part: m.part,
                    category: m.category,
                    shader: m.shader,
                    diffuse: m.diffuse,
                    overlay: m.overlay,
                    positions: model::slice(&m.positions)?.to_vec(),
                    normals: model::slice(&m.normals)?.to_vec(),
                    uv: model::slice(&m.uv)?.to_vec(),
                    indices: model::slice(&m.indices)?.to_vec(),
                    palette: model::slice(&m.palette)?.to_vec(),
                    joints: model::slice(&m.joints)?.to_vec(),
                    weights: model::slice(&m.weights)?.to_vec(),
                });
            }
            Ok(Self {
                parts,
                rig: data.rig,
                outfit: data.outfit,
                outfit_bytes: model::slice(&data.outfit_bytes)?.to_vec(),
                deltas: model::slice(&data.deltas)?.to_vec(),
            })
        }
    }

    pub(super) fn unpack(&self, vfs: &Vfs) -> Result<model::Model> {
        let meshes = self
            .parts
            .iter()
            .map(|m| SimMeshV1 {
                part: m.part,
                category: m.category,
                shader: m.shader,
                diffuse: m.diffuse,
                overlay: m.overlay,
                positions: m.positions.as_slice().into(),
                normals: m.normals.as_slice().into(),
                uv: m.uv.as_slice().into(),
                indices: m.indices.as_slice().into(),
                palette: m.palette.as_slice().into(),
                joints: m.joints.as_slice().into(),
                weights: m.weights.as_slice().into(),
            })
            .collect::<Vec<_>>();
        let data = SimModelV2 {
            rig: self.rig,
            outfit: self.outfit,
            outfit_bytes: self.outfit_bytes.as_slice().into(),
            meshes: meshes.as_slice().into(),
            deltas: self.deltas.as_slice().into(),
        };
        // SAFETY: Self and the mesh descriptors outlive the synchronous copy.
        unsafe { model::Model::copy(&data, vfs) }
    }
}
