use super::{mlod, modl::Lod, reader::Reader, vbuf, vrtf, Error, Rcol, Target};
use oh_dbpf::Tgi;

/// Binding for a single palette slot, in the MLOD group's order.
#[derive(Debug)]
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
            (Some(indices), Some(weights))
                if indices.index == 0
                    && weights.index == 0
                    && indices.format == 4
                    && weights.format == 5 =>
            {
                let joints = skin_joints(
                    graph.chunk(group.skin, b"SKIN", "SKIN block")?.data,
                    &group.bones,
                )?;
                let base = u32::try_from(result.palette.len())
                    .map_err(|_| Error::Invalid("skin palette size"))?;
                for vertex in bytes.chunks_exact(layout.stride) {
                    let i: [u8; 4] = vertex
                        .get(indices.offset..)
                        .and_then(|tail| tail.first_chunk())
                        .copied()
                        .ok_or(Error::Truncated("blend indices"))?;
                    let w: [u8; 4] = vertex
                        .get(weights.offset..)
                        .and_then(|tail| tail.first_chunk())
                        .copied()
                        .ok_or(Error::Truncated("blend weights"))?;
                    result.influences.push(influence(i, w, base, joints.len())?);
                }
                result.palette.extend(joints);
            }
            _ => return Err(Error::Invalid("unsupported object blend declaration")),
        }
    }
    Ok(result)
}

fn skin_joints(data: &[u8], bones: &[u32]) -> Result<Vec<SkinJoint>, Error> {
    let mut reader = Reader::tagged(data, b"SKIN", "SKIN")?;
    if reader.word()? != 1 || reader.count()? != bones.len() {
        return Err(Error::Invalid("SKIN version or joint count"));
    }
    for &hash in bones {
        if reader.word()? != hash {
            return Err(Error::Invalid("MLOD/SKIN palette disagreement"));
        }
    }
    let mut joints = Vec::new();
    for &hash in bones {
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
    Ok(joints)
}

fn influence(
    indices: [u8; 4],
    weights: [u8; 4],
    base: u32,
    count: usize,
) -> Result<([u32; 4], [f32; 4]), Error> {
    // The declaration is UBYTE4 indices and D3DCOLOR weights (memory order BGRA).
    let [b, g, r, a] = weights;
    let weights = [r, g, b, a];
    // The downstream palette expects normalized influences; preserve authored
    // values instead of rescaling an unverified blend declaration.
    if !matches!(weights.iter().map(|&w| u16::from(w)).sum::<u16>(), 0 | 255) {
        return Err(Error::Invalid("unnormalized object blend weights"));
    }
    let mut joints = [0; 4];
    for lane in 0..4 {
        if weights[lane] == 0 {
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
    Ok((joints, weights.map(|w| f32::from(w) / 255.)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fractional_blend_weights_follow_color_lanes_and_local_palette() {
        let (j, w) = influence([3, 2, 1, 255], [25, 100, 130, 0], 7, 4).unwrap();
        assert_eq!(j, [10, 9, 8, 0]);
        assert_eq!(w, [130. / 255., 100. / 255., 25. / 255., 0.]);
        assert!(influence([4, 0, 0, 0], [0, 0, 255, 0], 0, 4).is_err());
        assert!(influence([0; 4], [0, 0, 200, 0], 0, 4).is_err());
    }
}
