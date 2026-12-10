use oh_dbpf::Tgi;

use super::{mesh::TextureBinding, reader::Reader, Chunk, Error, Rcol, Target};

const UV_SCALES: u32 = 0x4205_20e9;
const UV_SCALE: u32 = 0x159b_a53e;
const UV_OFFSET: u32 = 0x5758_2869;
const POS_SCALE: u32 = 0x4876_48e5;
const POS_OFFSET: u32 = 0x790e_bf2c;

/// A named material for one group of an internal MLOD.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterialVariant {
    pub lod: Tgi,
    pub group: usize,
    pub name: u32,
    pub material: Tgi,
    pub textures: Vec<TextureBinding>,
}

impl Rcol<'_> {
    /// Resolves named material states of the first MLOD block.
    pub fn material_variants(&self) -> Result<Vec<MaterialVariant>, Error> {
        self.material_variants_from(self.mlod_chunk(None)?)
    }

    /// Resolves named material states of the MLOD with this internal key.
    pub fn material_variants_for(&self, key: Tgi) -> Result<Vec<MaterialVariant>, Error> {
        self.material_variants_from(self.mlod_chunk(Some(key))?)
    }

    fn material_variants_from(&self, lod: &Chunk<'_>) -> Result<Vec<MaterialVariant>, Error> {
        let mut variants = Vec::new();
        for (group, mesh) in super::mlod::parse(lod.data)?.into_iter().enumerate() {
            let Some(Target::Chunk(index)) = self.resolve(mesh.material) else {
                continue;
            };
            let data = self.chunks[index].data;
            if !data.starts_with(b"MTST") {
                continue;
            }
            let mut set = Reader::tagged(data, b"MTST", "MTST")?;
            let version = set.word()?;
            if version != 0x200 {
                return Err(Error::Version(version));
            }
            set.skip(8)?;
            let count = set.count()?;
            if count > set.remaining().len() / 8 {
                return Err(Error::Truncated("MTST entries"));
            }
            for _ in 0..count {
                let reference = set.word()?;
                let name = set.word()?;
                let matd = self.chunk(reference, b"MATD", "MTST material")?;
                let mut material = Material::default();
                material.read_material(self, matd.data)?;
                variants.push(MaterialVariant {
                    lod: lod.tgi,
                    group,
                    name,
                    material: matd.tgi,
                    textures: material.textures,
                });
            }
        }
        Ok(variants)
    }
}

pub(super) struct Material {
    pub(super) materials: Vec<Tgi>,
    pub(super) textures: Vec<TextureBinding>,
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
        material.read_ref(graph, primary, true)?;
        if transform != primary {
            material.read_ref(graph, transform, false)?;
        }
        Ok(material)
    }

    fn read_ref(&mut self, graph: &Rcol<'_>, reference: u32, allow_set: bool) -> Result<(), Error> {
        let Some(key) = graph.key(reference) else {
            return Ok(());
        };
        self.materials.push(key);
        let Some(Target::Chunk(index)) = graph.resolve(reference) else {
            return Ok(());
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
            self.read_ref(graph, default, false)?;
            let uv = self.packed_uv_scale;
            for _ in 0..count {
                let reference = set.word()?;
                set.skip(4)?;
                if reference != default {
                    self.read_ref(graph, reference, false)?;
                }
            }
            self.packed_uv_scale = uv;
        } else if data.starts_with(b"MATD") {
            self.read_material(graph, data)?;
        }
        Ok(())
    }

    fn read_material(&mut self, graph: &Rcol<'_>, data: &[u8]) -> Result<(), Error> {
        let mut header = Reader::tagged(data, b"MATD", "MATD")?;
        let version = header.word()?;
        header.skip(12)?;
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
        Ok(())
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
