use oh_dbpf::Tgi;

use crate::rcol::{self, material, reader::Reader, TextureBinding};

/// A structural or semantic failure in body geometry.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("GEOM placeholder")]
    Placeholder,
    #[error(transparent)]
    Rcol(#[from] rcol::Error),
    #[error("unsupported GEOM version {0}")]
    Version(u32),
    #[error("unsupported GEOM attribute {usage} with encoding {encoding} and width {width}")]
    Attribute {
        usage: u32,
        encoding: u32,
        width: u8,
    },
    #[error("unsupported GEOM index stream count {0}")]
    IndexStreams(usize),
    #[error("unsupported GEOM index width {0}")]
    IndexWidth(u8),
    #[error("GEOM vertex index {index} exceeds {count} vertices")]
    VertexIndex { index: u32, count: usize },
    #[error("GEOM bone index {index} exceeds a palette of {count} bones")]
    BoneIndex { index: u8, count: usize },
    #[error("GEOM {field} index {index} exceeds a table of {count} keys")]
    ResourceIndex {
        field: &'static str,
        index: usize,
        count: usize,
    },
}

/// Embedded material with slot bindings resolved against the local GEOM key table.
#[derive(Debug)]
pub struct Material<'a> {
    pub shader: u32,
    pub textures: Vec<TextureBinding>,
    pub parameters: &'a [u8],
}

/// Original descriptor of a vertex attribute in the interleaved source buffer.
#[derive(Debug)]
pub struct Attribute {
    pub usage: u32,
    pub encoding: u32,
    pub width: u8,
}

/// Decoded PC body geometry. Each present column is indexed by vertex ordinal.
#[derive(Debug)]
pub struct Geom<'a> {
    pub version: u32,
    pub merge_group: u32,
    pub sort_order: u32,
    pub vertex_count: usize,
    pub positions: Option<Vec<[f32; 3]>>,
    pub normals: Option<Vec<[f32; 3]>>,
    pub tangents: Option<Vec<[f32; 3]>>,
    pub uv_channels: Vec<Vec<[f32; 2]>>,
    pub bone_indices: Option<Vec<[u8; 4]>>,
    pub bone_weights: Option<Vec<[f32; 4]>>,
    pub color_tags: Option<Vec<u32>>,
    /// IDs used to match deformers. These are independent of vertex ordinals.
    pub vertex_ids: Option<Vec<u32>>,
    /// Triangle indices into the decoded vertex columns, in source order.
    pub indices: Vec<u32>,
    pub index_width: u8,
    pub bone_hashes: Vec<u32>,
    pub skin_controller: Option<Tgi>,
    pub material: Option<Material<'a>>,
    pub keys: Vec<Tgi>,
    pub attributes: Vec<Attribute>,
    /// Byte stride shared by all interleaved source vertices.
    pub vertex_stride: usize,
    /// Source vertex records, including data for unrecognized attribute usages.
    pub vertex_bytes: &'a [u8],
}

impl Geom<'_> {
    /// Whether indexed triangles can be submitted from these positions.
    pub fn has_geometry(&self) -> bool {
        self.positions.is_some() && !self.indices.is_empty()
    }
}

/// Reads a standalone GEOM chunk or the first GEOM in an RCOL container.
pub fn parse(bytes: &[u8]) -> Result<Geom<'_>, Error> {
    if bytes == [0] {
        return Err(Error::Placeholder);
    }
    let graph;
    let bytes = if bytes.starts_with(b"GEOM") {
        bytes
    } else {
        graph = rcol::parse(bytes)?;
        graph
            .chunks
            .iter()
            .find(|chunk| chunk.has_tag(b"GEOM"))
            .ok_or(rcol::Error::Reference("GEOM chunk"))?
            .data
    };
    let mut header = Reader::tagged(bytes, b"GEOM", "GEOM header")?;
    let version = header.word()?;
    if version != 5 {
        return Err(Error::Version(version));
    }
    let split = header.count()?;
    let (body, keys) = header
        .remaining()
        .split_at_checked(split)
        .ok_or(rcol::Error::Truncated("GEOM key table offset"))?;
    let mut body = Reader::new(body, "GEOM body");
    let keys = parse_keys(keys, body.count()?)?;
    let shader = body.word()?;
    let material = if shader == 0 {
        None
    } else {
        let size = body.count()?;
        Some(parse_material(shader, body.take(size)?, &keys)?)
    };
    let merge_group = body.word()?;
    let sort_order = body.word()?;
    let vertex_count = body.count()?;
    let layout = Layout::parse(&mut body)?;
    if layout.stride == 0 && vertex_count != 0 {
        return Err(rcol::Error::Invalid("GEOM vertex stride").into());
    }
    let vertex_bytes = vertex_count
        .checked_mul(layout.stride)
        .ok_or(rcol::Error::Truncated("GEOM vertices"))?;
    let vertices = body.take(vertex_bytes)?;
    let (index_width, indices) = parse_indices(&mut body, vertex_count)?;
    let skin_controller = resource_key(&keys, body.count()?, "skin controller")?;
    let bone_count = body.count()?;
    let bone_bytes = bone_count
        .checked_mul(4)
        .ok_or(rcol::Error::Truncated("GEOM bone palette"))?;
    let mut palette = Reader::new(body.take(bone_bytes)?, "GEOM bone palette");
    let bone_hashes = (0..bone_count)
        .map(|_| palette.word())
        .collect::<Result<Vec<_>, _>>()?;
    if !body.remaining().is_empty() {
        return Err(rcol::Error::Invalid("GEOM body size").into());
    }
    let column = |offset| layout.float_column::<3>(vertices, offset);
    let bone_indices = layout.column(vertices, layout.bone_indices, |mut data| data.array())?;
    let bone_weights = layout.float_column::<4>(vertices, layout.bone_weights)?;
    validate_bones(bone_indices.as_deref(), bone_weights.as_deref(), bone_count)?;
    let uv_channels = layout
        .uvs
        .iter()
        .map(|&offset| layout.read_column(vertices, offset, read_floats::<2>))
        .collect::<Result<_, _>>()?;
    Ok(Geom {
        version,
        merge_group,
        sort_order,
        vertex_count,
        positions: column(layout.positions)?,
        normals: column(layout.normals)?,
        tangents: column(layout.tangents)?,
        uv_channels,
        bone_indices,
        bone_weights,
        color_tags: layout.column(vertices, layout.color_tags, |mut value| value.word())?,
        vertex_ids: layout.column(vertices, layout.vertex_ids, |mut value| value.word())?,
        indices,
        index_width,
        bone_hashes,
        skin_controller,
        material,
        keys,
        attributes: layout.attributes,
        vertex_stride: layout.stride,
        vertex_bytes: vertices,
    })
}

fn parse_keys(bytes: &[u8], claimed_size: usize) -> Result<Vec<Tgi>, Error> {
    if bytes.len() != claimed_size {
        return Err(rcol::Error::Invalid("GEOM key table size").into());
    }
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let mut reader = Reader::new(bytes, "GEOM key table");
    let count = reader.count()?;
    if count.checked_mul(16) != Some(reader.remaining().len()) {
        return Err(rcol::Error::Invalid("GEOM key count").into());
    }
    (0..count)
        .map(|_| {
            Ok(Tgi {
                type_id: reader.word()?,
                group: reader.word()?,
                instance: u64::from_le_bytes(reader.array()?),
            })
        })
        .collect()
}

fn resource_key(keys: &[Tgi], index: usize, field: &'static str) -> Result<Option<Tgi>, Error> {
    if index == u32::MAX as usize || (index == 0 && keys.is_empty()) {
        return Ok(None);
    }
    let key = keys.get(index).copied().ok_or(Error::ResourceIndex {
        field,
        index,
        count: keys.len(),
    })?;
    Ok((key.type_id != 0).then_some(key))
}

fn parse_material<'a>(shader: u32, bytes: &'a [u8], keys: &[Tgi]) -> Result<Material<'a>, Error> {
    let mut textures = Vec::new();
    for parameter in material::parameters(bytes)? {
        let material::Parameter {
            hash,
            kind,
            words,
            mut value,
        } = parameter?;
        if kind != 4 {
            continue;
        }
        let key = match words {
            4 => resource_key(keys, value.count()?, "material key")?,
            5 => Some(value.itg()?),
            _ => None,
        };
        if let Some(texture) = key.filter(|key| key.type_id != 0) {
            textures.push(TextureBinding {
                parameter: hash,
                texture,
            });
        }
    }
    Ok(Material {
        shader,
        textures,
        parameters: bytes,
    })
}

fn parse_indices(body: &mut Reader<'_>, vertices: usize) -> Result<(u8, Vec<u32>), Error> {
    let streams = body.count()?;
    if streams != 1 {
        return Err(Error::IndexStreams(streams));
    }
    let width = body.array::<1>()?[0];
    if !matches!(width, 2 | 4) {
        return Err(Error::IndexWidth(width));
    }
    let count = body.count()?;
    if count % 3 != 0 {
        return Err(rcol::Error::Invalid("GEOM triangle index count").into());
    }
    let size = count
        .checked_mul(usize::from(width))
        .ok_or(rcol::Error::Truncated("GEOM indices"))?;
    let mut reader = Reader::new(body.take(size)?, "GEOM indices");
    let indices = (0..count)
        .map(|_| {
            let index = if width == 2 {
                u32::from(u16::from_le_bytes(reader.array()?))
            } else {
                reader.word()?
            };
            if index as usize >= vertices {
                return Err(Error::VertexIndex {
                    index,
                    count: vertices,
                });
            }
            Ok(index)
        })
        .collect::<Result<_, _>>()?;
    Ok((width, indices))
}

#[derive(Default)]
struct Layout {
    stride: usize,
    attributes: Vec<Attribute>,
    positions: Option<usize>,
    normals: Option<usize>,
    tangents: Option<usize>,
    uvs: Vec<usize>,
    bone_indices: Option<usize>,
    bone_weights: Option<usize>,
    color_tags: Option<usize>,
    vertex_ids: Option<usize>,
}

impl Layout {
    fn parse(body: &mut Reader<'_>) -> Result<Self, Error> {
        let count = body.count()?;
        let size = count
            .checked_mul(9)
            .ok_or(rcol::Error::Truncated("GEOM attributes"))?;
        let mut fields = Reader::new(body.take(size)?, "GEOM attributes");
        let mut layout = Self::default();
        for _ in 0..count {
            let usage = fields.word()?;
            let encoding = fields.word()?;
            let width = fields.array::<1>()?[0];
            if width == 0 {
                return Err(rcol::Error::Invalid("GEOM zero-width attribute").into());
            }
            let offset = layout.stride;
            layout.stride = offset
                .checked_add(usize::from(width))
                .ok_or(rcol::Error::Invalid("GEOM vertex stride"))?;
            let slot = match (usage, encoding, width) {
                (1, 1, 12) => Some(&mut layout.positions),
                (2, 1, 12) => Some(&mut layout.normals),
                (3, 1, 8) => {
                    layout.uvs.push(offset);
                    None
                }
                (4, 2, 4) => Some(&mut layout.bone_indices),
                (5, 1, 16) => Some(&mut layout.bone_weights),
                (6, 1, 12) => Some(&mut layout.tangents),
                (7, 3, 4) => Some(&mut layout.color_tags),
                (10, 4, 4) => Some(&mut layout.vertex_ids),
                (1..=7 | 10, _, _) => {
                    return Err(Error::Attribute {
                        usage,
                        encoding,
                        width,
                    })
                }
                _ => None,
            };
            if let Some(slot) = slot {
                if slot.replace(offset).is_some() {
                    return Err(rcol::Error::Invalid("GEOM duplicate vertex attribute").into());
                }
            }
            layout.attributes.push(Attribute {
                usage,
                encoding,
                width,
            });
        }
        Ok(layout)
    }

    fn read_column<T>(
        &self,
        bytes: &[u8],
        offset: usize,
        read: impl Fn(Reader<'_>) -> Result<T, rcol::Error>,
    ) -> Result<Vec<T>, Error> {
        bytes
            .chunks_exact(self.stride)
            .map(|vertex| {
                read(Reader::new(&vertex[offset..], "GEOM vertex attribute")).map_err(Error::from)
            })
            .collect()
    }

    fn column<T>(
        &self,
        bytes: &[u8],
        offset: Option<usize>,
        read: impl Fn(Reader<'_>) -> Result<T, rcol::Error>,
    ) -> Result<Option<Vec<T>>, Error> {
        offset
            .map(|offset| self.read_column(bytes, offset, read))
            .transpose()
    }

    fn float_column<const N: usize>(
        &self,
        bytes: &[u8],
        offset: Option<usize>,
    ) -> Result<Option<Vec<[f32; N]>>, Error> {
        self.column(bytes, offset, read_floats::<N>)
    }
}

fn read_floats<const N: usize>(mut data: Reader<'_>) -> Result<[f32; N], rcol::Error> {
    let mut components = [0.; N];
    for component in &mut components {
        *component = f32::from_bits(data.word()?);
        if !component.is_finite() {
            return Err(rcol::Error::Invalid("GEOM nonfinite vertex component"));
        }
    }
    Ok(components)
}

fn validate_bones(
    indices: Option<&[[u8; 4]]>,
    weights: Option<&[[f32; 4]]>,
    count: usize,
) -> Result<(), Error> {
    if let Some(indices) = indices {
        for (vertex, bones) in indices.iter().enumerate() {
            for (channel, &index) in bones.iter().enumerate() {
                if weights.is_some_and(|weights| weights[vertex][channel] == 0.) {
                    continue;
                }
                if usize::from(index) >= count {
                    return Err(Error::BoneIndex { index, count });
                }
            }
        }
    }
    Ok(())
}
