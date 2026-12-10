use super::{reader::Reader, Error};

/// One mesh group sharing a buffer range and a material.
#[derive(Debug)]
pub struct Group {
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
            row.skip_items(states, 20)?;
            Ok(Group {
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
