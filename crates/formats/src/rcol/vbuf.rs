use super::{reader::Reader, Error};

/// An undecoded vertex stream.
#[derive(Debug)]
pub struct VertexBuffer<'a> {
    /// Buffer flags, including implicit shadow layout hints.
    pub flags: u32,
    /// Raw reference to the swizzle metadata.
    pub swizzle: u32,
    /// Vertex bytes in native storage order.
    pub data: &'a [u8],
}

/// Parses a VBUF block without allocating a vertex array.
pub fn parse(data: &[u8]) -> Result<VertexBuffer<'_>, Error> {
    let mut reader = Reader::tagged(data, b"VBUF", "VBUF")?;
    reader.skip(4)?;
    Ok(VertexBuffer {
        flags: reader.word()?,
        swizzle: reader.word()?,
        data: reader.remaining(),
    })
}
