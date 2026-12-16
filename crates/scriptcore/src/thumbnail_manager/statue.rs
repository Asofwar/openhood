//! Freeze the same local pose and outfit morphs used for the scene draw.
//! The sculpture owns triangle data; no live model or builder handle escapes.
use crate::{
    sculpture::{self, Vertex},
    sim_frame::{pose, JointRotationV1, JointTranslationV1, SimSampleV1},
    sim_models::Model,
};
use oh_dbpf::Tgi;

pub(crate) fn capture(
    model: &Model,
    rig: Option<Tgi>,
    samples: &[SimSampleV1],
    rotations: &[JointRotationV1],
    translations: &[JointTranslationV1],
) -> Option<Vec<u8>> {
    let vfs = crate::resources::player_vfs().ok()?;
    let read = |key| {
        let entry = vfs
            .get(&key)
            .ok_or_else(|| anyhow::anyhow!("missing sculpture input {key}"))?;
        vfs.read(&entry)
    };
    let rig = rig
        .or_else(|| model.rig(None))
        .or_else(|| model.character.rig_key())?;
    let skeleton = pose::load_skeleton(rig, read).ok()?;
    let deltas = model
        .adjustments(vfs)
        .into_iter()
        .map(|d| (d.delta, d.weight))
        .collect::<Vec<_>>();
    let pose = pose::sample_pose(&skeleton, samples, &deltas, read).ok()?;
    let pose = pose::apply_joint_overrides(&skeleton, pose, rotations, translations).ok()?;
    let shape = model.character.deform(vfs, &model.scene).ok()?;
    let mut normal_matrices = Vec::with_capacity(pose.skinning().len());
    for &matrix in pose.skinning() {
        let mut linear = matrix;
        linear.w_axis = [0., 0., 0., 1.].into();
        if !linear.is_finite() || linear.determinant() == 0. {
            return None;
        }
        normal_matrices.push(linear.inverse().transpose());
    }
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for mesh in shape.meshes {
        let geom = mesh.source;
        let base = u32::try_from(vertices.len()).ok()?;
        let count = mesh.positions.len();
        if !geom.indices.len().is_multiple_of(3)
            || geom.indices.iter().any(|&i| i as usize >= count)
        {
            return None;
        }
        let slots = geom
            .bone_hashes
            .iter()
            .map(|&hash| skeleton.slot(hash))
            .collect::<Vec<_>>();
        let start = vertices.len();
        for (i, &position) in mesh.positions.iter().enumerate() {
            let normal = match mesh.normals.as_deref() {
                Some(normals) => *normals.get(i)?,
                None => [0.; 3],
            };
            let uv = match geom.uv_channels.first() {
                Some(uvs) => *uvs.get(i)?,
                None => [0.; 2],
            };
            let mut vertex = Vertex {
                position,
                normal,
                uv,
            };
            match (&geom.bone_indices, &geom.bone_weights) {
                (Some(joints), Some(weights)) => {
                    apply_weights(&mut vertex, *joints.get(i)?, *weights.get(i)?, |id| {
                        let slot = (*slots.get(id)?)?;
                        let p = pose.skinning().get(slot)?.transform_point3(position.into());
                        let n = normal_matrices.get(slot)?.transform_vector3(normal.into());
                        Some((p.to_array(), n.to_array()))
                    })?;
                }
                (None, None) => {}
                _ => return None,
            }
            vertices.push(vertex);
        }
        if mesh.normals.is_none() {
            face_normals(&mut vertices[start..], &geom.indices);
        }
        for &index in &geom.indices {
            indices.push(base.checked_add(index)?);
        }
    }
    if indices.is_empty() {
        return None;
    }
    sculpture::encode(&vertices, &indices)
}

fn apply_weights(
    vertex: &mut Vertex,
    joints: [u8; 4],
    weights: [f32; 4],
    transform: impl Fn(usize) -> Option<([f32; 3], [f32; 3])>,
) -> Option<()> {
    let mut p = [0.; 3];
    let mut n = [0.; 3];
    let mut sum = 0.;
    for (joint, weight) in joints.into_iter().zip(weights) {
        if weight == 0. {
            continue;
        }
        if !weight.is_finite() || weight < 0. {
            return None;
        }
        let (pos, normal) = transform(usize::from(joint))?;
        sum += weight;
        for axis in 0..3 {
            p[axis] += pos[axis] * weight;
            n[axis] += normal[axis] * weight;
        }
    }
    if sum > 0. {
        vertex.position = p.map(|value| value / sum);
        vertex.normal = unit(n);
    }
    Some(())
}

fn unit(n: [f32; 3]) -> [f32; 3] {
    let length = n.iter().map(|x| x * x).sum::<f32>().sqrt();
    if length > 0. {
        n.map(|x| x / length)
    } else {
        n
    }
}

// The caller has already checked the mesh-local triangle indices.
fn face_normals(vertices: &mut [Vertex], indices: &[u32]) {
    for tri in indices.chunks_exact(3) {
        let v = |j: usize| vertices[tri[j] as usize].position;
        let edge = |j| std::array::from_fn::<_, 3, _>(|i| v(j)[i] - v(0)[i]);
        let [a, b, c] = edge(1);
        let [d, e, f] = edge(2);
        let cross = [b * f - c * e, c * d - a * f, a * e - b * d];
        for &index in tri {
            let n = &mut vertices[index as usize].normal;
            for axis in 0..3 {
                n[axis] += cross[axis];
            }
        }
    }
    for vertex in vertices {
        vertex.normal = unit(vertex.normal);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vertex(position: [f32; 3]) -> Vertex {
        Vertex {
            position,
            normal: [0.; 3],
            uv: [0.; 2],
        }
    }

    #[test]
    fn unweighted_bones_need_no_slot_and_unequal_weights_are_normalized() {
        let mut v = vertex([3., 2., 1.]);
        apply_weights(&mut v, [255; 4], [0.; 4], |_| None).unwrap();
        assert_eq!(v.position, [3., 2., 1.]);
        let transform = |i| match i {
            1 => Some(([2., 1., 0.], [0., 1., 0.])),
            2 => Some(([6., 1., 0.], [0., 2., 0.])),
            _ => None,
        };
        apply_weights(&mut v, [1, 2, 255, 255], [1., 3., 0., 0.], transform).unwrap();
        assert_eq!(v.position, [5., 1., 0.]);
        assert_eq!(v.normal, [0., 1., 0.]);
        assert!(apply_weights(&mut v, [255; 4], [1.; 4], transform).is_none());
    }

    #[test]
    fn absent_normals_follow_the_posed_surface() {
        let mut vertices = [
            vertex([1., 0., 0.]),
            vertex([2., 0., 0.]),
            vertex([1., 2., 0.]),
        ];
        face_normals(&mut vertices, &[0, 1, 2]);
        assert!(vertices.iter().all(|v| v.normal == [0., 0., 1.]));
    }
}
