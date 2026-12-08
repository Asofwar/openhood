use oh_dbpf::Tgi;

use super::{mesh::TextureBinding, reader::Reader, Error, Rcol, Target};

const UV_SCALES: u32 = 0x4205_20e9;
const UV_SCALE: u32 = 0x159b_a53e;
const UV_OFFSET: u32 = 0x5758_2869;
const POS_SCALE: u32 = 0x4876_48e5;
const POS_OFFSET: u32 = 0x790e_bf2c;

pub(super) struct Material {
    pub(super) materials: Vec<Tgi>,
    pub(super) textures: Vec<TextureBinding>,
    pub(super) shader: Option<u32>,
    pub(super) packed_uv_scale: f32,
    pub(super) uv_scale: [f32; 2],
    pub(super) uv_offset: [f32; 2],
    pub(super) pos_scale: [f32; 3],
    pub(super) pos_offset: [f32; 3],
}

impl Default for Material {
    fn default() -> Self {
        Self {
            materials: Vec::new(),
            textures: Vec::new(),
            shader: None,
            packed_uv_scale: 1.0 / 32767.0,
            uv_scale: [1.0; 2],
            uv_offset: [0.0; 2],
            pos_scale: [1.0; 3],
            pos_offset: [0.0; 3],
        }
    }
}

impl Material {
    pub(super) fn load(graph: &Rcol<'_>, primary: u32, transform: u32) -> Result<Self, Error> {
        let mut material = Self::default();
        material.shader = material.read_ref(graph, primary, true)?;
        if transform != primary {
            let _ = material.read_ref(graph, transform, false)?;
        }
        Ok(material)
    }

    fn read_ref(
        &mut self,
        graph: &Rcol<'_>,
        reference: u32,
        allow_set: bool,
    ) -> Result<Option<u32>, Error> {
        let Some(key) = graph.key(reference) else {
            return Ok(None);
        };
        self.materials.push(key);
        let Some(Target::Chunk(index)) = graph.resolve(reference) else {
            return Ok(None);
        };
        let data = graph.chunks[index].data;
        if allow_set && data.starts_with(b"MTST") {
            let mut set = Reader::tagged(data, b"MTST", "MTST")?;
            set.skip(8)?;
            let default = set.word()?;
            let count = set.count()?;
            if count > set.remaining().len() / 8 {
                return Err(Error::Truncated("MTST entries"));
            }
            let shader = self.read_ref(graph, default, false)?;
            let uv = self.packed_uv_scale;
            for _ in 0..count {
                let reference = set.word()?;
                set.skip(4)?;
                if reference != default {
                    let _ = self.read_ref(graph, reference, false)?;
                }
            }
            self.packed_uv_scale = uv;
            Ok(shader)
        } else if data.starts_with(b"MATD") {
            self.read_material(graph, data)
        } else {
            Ok(None)
        }
    }

    pub(super) fn read_material(
        &mut self,
        graph: &Rcol<'_>,
        data: &[u8],
    ) -> Result<Option<u32>, Error> {
        let mut header = Reader::tagged(data, b"MATD", "MATD")?;
        let version = header.word()?;
        header.skip(4)?;
        let shader = header.word()?;
        header.skip(4)?;
        if version >= 0x103 {
            header.skip(8)?;
        }
        for parameter in parameters(header.remaining())? {
            let Parameter {
                hash: parameter,
                kind,
                words,
                mut value,
            } = parameter?;
            if kind == 4 {
                let texture = match words {
                    4 => graph.key(value.word()?),
                    5 => Some(value.itg()?),
                    _ => None,
                };
                if let Some(texture) = texture.filter(|key| key.type_id != 0) {
                    self.textures.push(TextureBinding { parameter, texture });
                }
            } else if kind == 1 {
                match parameter {
                    UV_SCALES if words >= 1 => {
                        let scale = f32::from_le_bytes(value.array()?);
                        if scale.is_finite() && scale != 0.0 {
                            self.packed_uv_scale = scale;
                        }
                    }
                    UV_SCALE if words >= 2 => read_components(&mut value, &mut self.uv_scale)?,
                    UV_OFFSET if words >= 2 => read_components(&mut value, &mut self.uv_offset)?,
                    POS_SCALE if words >= 3 => read_components(&mut value, &mut self.pos_scale)?,
                    POS_OFFSET if words >= 3 => read_components(&mut value, &mut self.pos_offset)?,
                    _ => {}
                }
            }
        }
        Ok((shader != 0).then_some(shader))
    }
}

pub(crate) struct Parameter<'a> {
    pub(crate) hash: u32,
    pub(crate) kind: u32,
    pub(crate) words: usize,
    pub(crate) value: Reader<'a>,
}

pub(crate) fn parameters(
    block: &[u8],
) -> Result<impl Iterator<Item = Result<Parameter<'_>, Error>>, Error> {
    let mut fields = Reader::new(block, "material parameter table");
    let tag = fields.array::<4>()?;
    if !matches!(&tag, b"MTNF" | b"MTRL") {
        return Err(Error::Invalid("material parameter tag"));
    }
    fields.skip(8)?;
    let count = fields.count()?;
    let size = count
        .checked_mul(16)
        .ok_or(Error::Truncated("material parameter table"))?;
    let mut fields = Reader::new(fields.take(size)?, "material parameter");
    Ok((0..count).map(move |_| {
        let hash = fields.word()?;
        let kind = fields.word()?;
        let words = fields.count()?;
        let offset = fields.count()?;
        let length = words
            .checked_mul(4)
            .ok_or(Error::Truncated("material parameter data"))?;
        let data = block
            .get(offset..)
            .and_then(|tail| tail.get(..length))
            .ok_or(Error::Truncated("material parameter data"))?;
        Ok(Parameter {
            hash,
            kind,
            words,
            value: Reader::new(data, "material value"),
        })
    }))
}

fn read_components(reader: &mut Reader<'_>, components: &mut [f32]) -> Result<(), Error> {
    for component in components {
        let value = f32::from_le_bytes(reader.array()?);
        if value.is_finite() {
            *component = value;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        rcol::{Chunk, DIFFUSE_MAP, FLAT_MIRROR_SHADER},
        types,
    };

    fn matd(shader: u32, texture: Tgi) -> Vec<u8> {
        let mut bytes = b"MATD".to_vec();
        for word in [0x100_u32, 0, shader, 0] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        bytes.extend_from_slice(b"MTRL");
        for word in [0_u32, 0, 1, DIFFUSE_MAP, 4, 5, 32] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        bytes.extend_from_slice(&texture.instance.to_le_bytes());
        bytes.extend_from_slice(&texture.type_id.to_le_bytes());
        bytes.extend_from_slice(&texture.group.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes
    }

    #[test]
    fn default_shader_ignores_material_set_variants_and_vertex_transforms() {
        let key = |type_id, instance| Tgi {
            type_id,
            group: 0,
            instance,
        };
        let textures = [11, 12, 13].map(|id| key(types::DDS, id));
        let mirror = matd(FLAT_MIRROR_SHADER, textures[0]);
        let opaque = matd(2, textures[1]);
        let transform = matd(3, textures[2]);
        let mut set = b"MTST".to_vec();
        for word in [0_u32, 0, 3, 2, 3, 0, 2, 0] {
            set.extend_from_slice(&word.to_le_bytes());
        }
        let keys = [
            key(types::MTST, 1),
            key(types::MATD, 2),
            key(types::MATD, 3),
            key(types::MATD, 4),
        ];
        let graph = Rcol {
            version: 3,
            public: 4,
            external: Vec::new(),
            chunks: keys
                .into_iter()
                .zip([set.as_slice(), &mirror, &opaque, &transform])
                .map(|(tgi, data)| Chunk { tgi, data })
                .collect(),
        };

        let direct = Material::load(&graph, 2, 4).unwrap();
        assert_eq!(direct.shader, Some(FLAT_MIRROR_SHADER));
        let variants = Material::load(&graph, 1, 4).unwrap();
        assert_eq!(variants.shader, Some(2));
        assert_eq!(variants.materials, [keys[0], keys[2], keys[1], keys[3]]);
        assert_eq!(
            variants.textures,
            [textures[1], textures[0], textures[2]].map(|texture| TextureBinding {
                parameter: DIFFUSE_MAP,
                texture
            })
        );
        assert_eq!(Material::load(&graph, 0, 4).unwrap().shader, None);
    }
}
