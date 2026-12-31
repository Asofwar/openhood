use super::{mlod, modl::Lod, reader::Reader, vbuf, vrtf, Error, Rcol, Target};
use oh_dbpf::Tgi;

/// Binding for a single palette slot, in the MLOD group's order.
#[derive(Clone, Copy, Debug)]
pub struct SkinJoint {
    pub hash: u32,
    /// Model-space to joint-space transform in row-major 3x4 order.
    pub inverse_bind: [[f32; 4]; 3],
}

/// SKIN palettes and VBUF channels aligned to the vertices of the decoded LOD.
#[derive(Default, Debug)]
pub struct MeshSkin {
    pub palette: Vec<SkinJoint>,
    pub influences: Vec<([u32; 4], [f32; 4])>,
    /// Some part stores its weights as FLOAT4. The rest pose of such a model
    /// can differ from its mesh.
    pub float_weights: bool,
}

impl Rcol<'_> {
    /// Reads the same internal or external MLOD selected for `decode_lod`.
    pub fn decode_lod_skin<B: AsRef<[u8]>>(
        &self,
        lod: &Lod,
        mut load_external: impl FnMut(Tgi) -> Option<B>,
    ) -> Result<MeshSkin, Error> {
        if self.key(lod.reference) != Some(lod.target) {
            return Err(Error::Reference("MODL LOD"));
        }
        match self.resolve(lod.reference) {
            Some(Target::Chunk(_)) => {
                decode(self, self.chunk(lod.reference, b"MLOD", "MLOD block")?.data)
            }
            Some(Target::External(key)) => {
                let bytes = load_external(key).ok_or(Error::Reference("external MLOD"))?;
                super::parse(bytes.as_ref())?.decode_mesh_skin()
            }
            None => Err(Error::Reference("MODL LOD")),
        }
    }

    /// Reads SKIN and blend declarations for the first internal MLOD.
    pub fn decode_mesh_skin(&self) -> Result<MeshSkin, Error> {
        let chunk = self
            .chunks
            .iter()
            .find(|chunk| chunk.has_tag(b"MLOD"))
            .ok_or(Error::Reference("MLOD block"))?;
        decode(self, chunk.data)
    }
}

/// The weights of a vertex that declares none, as in the doors of rabbit holes.
/// The vertex shaders for such meshes move it with the joint of the first index
/// alone; the other three can name another joint.
const RIGID: [f32; 4] = [1., 0., 0., 0.];

fn decode(graph: &Rcol<'_>, data: &[u8]) -> Result<MeshSkin, Error> {
    let mut result = MeshSkin::default();
    for group in mlod::parse(data)? {
        if group.vertex_count == 0 && group.primitive_count == 0 {
            continue;
        }
        let buffer = vbuf::parse(graph.chunk(group.vertex_buffer, b"VBUF", "VBUF")?.data)?;
        let layout = if group.vertex_format == 0 {
            vrtf::Layout::shadow(group.flags & 0x10 != 0 || buffer.flags == 0x5003)
        } else {
            vrtf::parse(graph.chunk(group.vertex_format, b"VRTF", "VRTF")?.data)?
        };
        let length = group
            .vertex_count
            .checked_mul(layout.stride)
            .ok_or(Error::Truncated("VBUF range"))?;
        let bytes = buffer
            .data
            .get(group.stream_offset..)
            .and_then(|tail| tail.get(..length))
            .ok_or(Error::Truncated("VBUF range"))?;
        result.influences.try_reserve(group.vertex_count)?;
        match (layout.channel(3), layout.channel(4)) {
            (None, None) => result.influences.resize(
                result.influences.len() + group.vertex_count,
                ([0; 4], [0.; 4]),
            ),
            (Some(indices), weights)
                if indices.index == 0
                    && indices.format == 4
                    && weights
                        .iter()
                        .all(|item| item.index == 0 && matches!(item.format, 3 | 5)) =>
            {
                let joints = skin_joints(
                    graph.chunk(group.skin, b"SKIN", "SKIN block")?.data,
                    &group.bones,
                )?;
                result.float_weights |= weights.is_some_and(|item| item.format == 3);
                let base = u32::try_from(result.palette.len())
                    .map_err(|_| Error::Invalid("skin palette size"))?;
                for vertex in bytes.chunks_exact(layout.stride) {
                    let i: [u8; 4] = vertex
                        .get(indices.offset..)
                        .and_then(|tail| tail.first_chunk())
                        .copied()
                        .ok_or(Error::Truncated("blend indices"))?;
                    let w = match weights {
                        Some(weights) if weights.format == 3 => {
                            float_weights(weights.decode(vertex, 1.)?)?
                        }
                        Some(weights) => vertex
                            .get(weights.offset..)
                            .and_then(|tail| tail.first_chunk())
                            .copied()
                            .ok_or(Error::Truncated("blend weights"))
                            .and_then(color_weights)?,
                        None => RIGID,
                    };
                    result.influences.push(influence(i, w, base, joints.len())?);
                }
                result.palette.extend(joints);
            }
            _ => return Err(Error::Invalid("unsupported object blend declaration")),
        }
    }
    Ok(result)
}

/// The joints in the order of the mesh, which the blend indices count. SKIN can
/// have them in another one, as in the model of the kraken, and can have joints
/// that the mesh does not use, as in the skill meter.
fn skin_joints(data: &[u8], bones: &[u32]) -> Result<Vec<SkinJoint>, Error> {
    let mut reader = Reader::tagged(data, b"SKIN", "SKIN")?;
    if reader.word()? != 1 {
        return Err(Error::Invalid("SKIN version"));
    }
    let mut names = Vec::new();
    for _ in 0..reader.count()? {
        names.push(reader.word()?);
    }
    let mut joints = Vec::new();
    for hash in names {
        let mut inverse_bind = [[0.; 4]; 3];
        for component in inverse_bind.iter_mut().flatten() {
            *component = f32::from_le_bytes(reader.array()?);
            if !component.is_finite() {
                return Err(Error::Invalid("SKIN inverse bind"));
            }
        }
        joints.push(SkinJoint { hash, inverse_bind });
    }
    if !reader.remaining().is_empty() {
        return Err(Error::Invalid("trailing SKIN data"));
    }
    bones
        .iter()
        .map(|bone| joints.iter().find(|joint| joint.hash == *bone).copied())
        .collect::<Option<_>>()
        .ok_or(Error::Invalid("MLOD/SKIN palette disagreement"))
}

/// D3DCOLOR weights, in the memory order BGRA.
fn color_weights([b, g, r, a]: [u8; 4]) -> Result<[f32; 4], Error> {
    let weights = [r, g, b, a];
    // The downstream palette expects normalized influences; preserve authored
    // values instead of rescaling an unverified blend declaration.
    if !matches!(weights.iter().map(|&w| u16::from(w)).sum::<u16>(), 0 | 255) {
        return Err(Error::Invalid("unnormalized object blend weights"));
    }
    Ok(weights.map(|w| f32::from(w) / 255.))
}

/// FLOAT4 weights, in the order of the indices. The vertex shaders use them as
/// they are, without the sum. In the game it differs from 1 by rounding alone.
fn float_weights(weights: [f32; 4]) -> Result<[f32; 4], Error> {
    if weights.iter().any(|&w| w < 0.) || (weights.iter().sum::<f32>() - 1.).abs() > 1e-5 {
        return Err(Error::Invalid("unnormalized object blend weights"));
    }
    Ok(weights)
}

fn influence(
    indices: [u8; 4],
    weights: [f32; 4],
    base: u32,
    count: usize,
) -> Result<([u32; 4], [f32; 4]), Error> {
    let mut joints = [0; 4];
    for lane in 0..4 {
        if weights[lane] == 0. {
            continue;
        }
        let slot = indices[lane];
        if usize::from(slot) >= count {
            return Err(Error::Invalid("blend index outside SKIN"));
        }
        joints[lane] = base
            .checked_add(u32::from(slot))
            .ok_or(Error::Invalid("skin palette size"))?;
    }
    Ok((joints, weights))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn joints_follow_the_order_of_the_mesh_and_not_of_the_skin() {
        let skin = |names: &[u32]| {
            let mut data = b"SKIN".to_vec();
            for word in [1, names.len() as u32].iter().chain(names) {
                data.extend(word.to_le_bytes());
            }
            for value in (0..names.len()).flat_map(|joint| [joint as f32 + 7.; 12]) {
                data.extend(value.to_le_bytes());
            }
            data
        };
        let read = |names: &[u32]| -> Vec<_> {
            let joints = skin_joints(&skin(names), &[20, 30]).unwrap();
            joints
                .iter()
                .map(|j| (j.hash, j.inverse_bind[0][0]))
                .collect()
        };
        assert_eq!(read(&[20, 30]), [(20, 7.), (30, 8.)]);
        assert_eq!(read(&[30, 20]), [(20, 8.), (30, 7.)]);
        // Joints that the mesh does not use change nothing.
        assert_eq!(read(&[30, 40, 20, 50]), [(20, 9.), (30, 7.)]);
        for names in [&[20, 40][..], &[20], &[20, 40, 50]] {
            assert!(skin_joints(&skin(names), &[20, 30]).is_err());
        }
    }
    #[test]
    fn fractional_blend_weights_follow_color_lanes_and_local_palette() {
        let weights = color_weights([25, 100, 130, 0]).unwrap();
        let (j, w) = influence([3, 2, 1, 255], weights, 7, 4).unwrap();
        assert_eq!(j, [10, 9, 8, 0]);
        assert_eq!(w, [130. / 255., 100. / 255., 25. / 255., 0.]);
        assert!(influence([4, 0, 0, 0], RIGID, 0, 4).is_err());
        assert!(color_weights([0, 0, 200, 0]).is_err());
    }
    #[test]
    fn float_weights_keep_their_order_and_must_make_one() {
        let weights = [0.7, 0.2, 0.1000005, 0.];
        assert_eq!(float_weights(weights).unwrap(), weights);
        for weights in [[0.; 4], [0.5, 0.4, 0., 0.], [1.5, -0.5, 0., 0.]] {
            assert!(float_weights(weights).is_err());
        }
    }
}
