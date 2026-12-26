use oh_dbpf::Tgi;

use super::{reader::Reader, Chunk, Error};

/// Geometry selected by a named MLOD state. Triangle indices address this group's vertices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeometryVariant {
    pub lod: oh_dbpf::Tgi,
    pub group: usize,
    pub name: u32,
    pub indices: Vec<u32>,
}

impl super::Rcol<'_> {
    /// Native draw ranges selected when this group has no entry for a nonzero state hash.
    pub fn base_geometry_for(&self, key: Tgi) -> Result<Vec<GeometryVariant>, Error> {
        let lod = self.mlod_chunk(Some(key))?;
        let mut groups = Vec::new();
        for (group, mesh) in parse(lod.data)?.into_iter().enumerate() {
            if mesh.primitive != 3 {
                return Err(Error::Primitive(mesh.primitive));
            }
            let count = mesh
                .primitive_count
                .checked_mul(3)
                .ok_or(Error::Invalid("base geometry triangles"))?;
            let mut indices = if count == 0 {
                Vec::new()
            } else {
                let index = super::ibuf::parse(
                    self.chunk(mesh.index_buffer, b"IBUF", "base geometry indices")?
                        .data,
                )?;
                index.read(mesh.start_index, count)?
            };
            let bias = super::mesh::rebasing_offset(&indices, &mesh)?;
            for index in &mut indices {
                *index -= bias;
            }
            groups.push(GeometryVariant {
                lod: key,
                group,
                name: 0,
                indices,
            });
        }
        Ok(groups)
    }

    /// Decodes named geometry states of the first MLOD block.
    pub fn geometry_variants(&self) -> Result<Vec<GeometryVariant>, Error> {
        self.geometry_variants_from(self.mlod_chunk(None)?)
    }

    /// Decodes named geometry states of the MLOD with this internal key.
    pub fn geometry_variants_for(&self, key: Tgi) -> Result<Vec<GeometryVariant>, Error> {
        self.geometry_variants_from(self.mlod_chunk(Some(key))?)
    }

    pub(super) fn mlod_chunk(&self, key: Option<Tgi>) -> Result<&Chunk<'_>, Error> {
        let mut chunks = self
            .chunks
            .iter()
            .filter(|chunk| key.map_or(true, |key| chunk.tgi == key) && chunk.has_tag(b"MLOD"));
        let chunk = chunks.next().ok_or(Error::Reference("MLOD"))?;
        if key.is_some() && chunks.next().is_some() {
            return Err(Error::Invalid("duplicate MLOD key"));
        }
        Ok(chunk)
    }

    fn geometry_variants_from(&self, lod: &Chunk<'_>) -> Result<Vec<GeometryVariant>, Error> {
        let mut variants = Vec::new();
        for (group, mesh) in parse(lod.data)?.into_iter().enumerate() {
            if mesh.geometry_states.is_empty() {
                continue;
            }
            if mesh.primitive != 3 {
                return Err(Error::Primitive(mesh.primitive));
            }
            let index = super::ibuf::parse(
                self.chunk(mesh.index_buffer, b"IBUF", "geometry state indices")?
                    .data,
            )?;
            for &(name, range) in &mesh.geometry_states {
                variants.push(GeometryVariant {
                    lod: lod.tgi,
                    group,
                    name,
                    indices: state_indices(&index, &mesh, range)?,
                });
            }
        }
        Ok(variants)
    }
}

/// Triangles of one geometry state, relative to the vertices of its group.
pub(super) fn state_indices(
    index: &super::ibuf::IndexBuffer<'_>,
    mesh: &Group,
    [start, min_vertex, count, triangles]: [u32; 4],
) -> Result<Vec<u32>, Error> {
    let index_count = (triangles as usize)
        .checked_mul(3)
        .ok_or(Error::Invalid("geometry state triangles"))?;
    let indices = index.read(start as usize, index_count)?;
    let end = min_vertex
        .checked_add(count)
        .ok_or(Error::Invalid("geometry state vertices"))?;
    if indices
        .iter()
        .any(|&i| i < min_vertex || i >= end || i as usize >= mesh.vertex_count)
    {
        return Err(Error::Invalid("geometry state index"));
    }
    Ok(indices)
}

/// One mesh group sharing a buffer range and a material.
#[derive(Debug)]
pub struct Group {
    /// Geometry state hash and its four native draw arguments.
    pub geometry_states: Vec<(u32, [u32; 4])>,
    /// Group name hash.
    pub name: u32,
    /// Raw material or material-set reference.
    pub material: u32,
    /// Raw vertex layout reference.
    pub vertex_format: u32,
    /// Raw vertex buffer reference.
    pub vertex_buffer: u32,
    /// Raw index buffer reference.
    pub index_buffer: u32,
    /// Primitive topology code.
    pub primitive: u8,
    /// Group flags following the primitive byte.
    pub flags: u32,
    /// Starting byte of this group in its vertex buffer.
    pub stream_offset: usize,
    /// Base vertex in the vertex stream.
    pub start_vertex: usize,
    /// Starting element in its index buffer.
    pub start_index: usize,
    /// Minimum vertex index advertised by the group.
    pub min_vertex: usize,
    /// Number of vertices in the group.
    pub vertex_count: usize,
    /// Number of topology primitives.
    pub primitive_count: usize,
    /// Raw reference to this group's SKIN palette and inverse binds.
    pub skin: u32,
    /// Ordered bone hashes referenced by local blend indices.
    pub bones: Vec<u32>,
    /// Optional scale/offset MATD reference.
    pub scale_material: u32,
}

/// Reads group descriptors from an MLOD block.
pub fn parse(data: &[u8]) -> Result<Vec<Group>, Error> {
    let mut reader = Reader::tagged(data, b"MLOD", "MLOD")?;
    reader.skip(4)?;
    let groups = reader.count()?;
    if groups > reader.remaining().len() / 92 {
        return Err(Error::Truncated("MLOD groups"));
    }
    (0..groups)
        .map(|_| {
            let length = reader.count()?;
            let mut row = Reader::new(reader.take(length)?, "MLOD group");
            let name = row.word()?;
            let material = row.word()?;
            let vertex_format = row.word()?;
            let vertex_buffer = row.word()?;
            let index_buffer = row.word()?;
            let flags = row.word()?;
            let stream_offset = row.count()?;
            let start_vertex = row.count()?;
            let start_index = row.count()?;
            let min_vertex = row.count()?;
            let vertex_count = row.count()?;
            let primitive_count = row.count()?;
            row.skip(24)?;
            let skin = row.word()?;
            let count = row.count()?;
            let bones = row
                .take(count.checked_mul(4).ok_or(Error::Truncated("MLOD bones"))?)?
                .chunks_exact(4)
                .map(|word| u32::from_le_bytes(word.try_into().unwrap()))
                .collect();
            let scale_material = row.word()?;
            let states = row.count()?;
            if states > row.remaining().len() / 20 {
                return Err(Error::Truncated("MLOD geometry states"));
            }
            let mut geometry_states = Vec::with_capacity(states);
            for _ in 0..states {
                geometry_states.push((
                    row.word()?,
                    [row.word()?, row.word()?, row.word()?, row.word()?],
                ));
            }
            Ok(Group {
                geometry_states,
                name,
                material,
                vertex_format,
                vertex_buffer,
                index_buffer,
                primitive: flags as u8,
                flags: flags >> 8,
                stream_offset,
                start_vertex,
                start_index,
                min_vertex,
                vertex_count,
                primitive_count,
                skin,
                bones,
                scale_material,
            })
        })
        .collect()
}
