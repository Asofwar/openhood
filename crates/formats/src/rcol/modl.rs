use oh_dbpf::Tgi;

use super::{reader::Reader, Error};

/// One model LOD with its package or internal chunk key.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lod {
    /// Detail-level ID including any shadow bits.
    pub id: u32,
    /// The model's LOD flags.
    pub flags: u32,
    /// Nearest and farthest camera distance at which the LOD is drawn.
    pub distances: [f32; 2],
    /// Resolved key for the MLOD.
    pub target: Tgi,
    pub(super) reference: u32,
}

impl Lod {
    /// Whether this LOD points to an external package resource.
    pub fn is_external(&self) -> bool {
        matches!(self.reference >> 28, 2 | 3)
    }
}

/// An unresolved entry from a MODL block.
#[derive(Debug)]
pub struct LodLink {
    /// Raw block reference.
    pub reference: u32,
    /// The model's LOD flags.
    pub flags: u32,
    /// Detail-level ID including any shadow bits.
    pub id: u32,
    /// Nearest camera distance at which the LOD is drawn (bytes 12..16).
    pub min_z: f32,
    /// Farthest camera distance at which the LOD is drawn (bytes 16..20).
    pub max_z: f32,
}

/// Parses the model LOD directory from a MODL block.
pub fn parse(data: &[u8]) -> Result<Vec<LodLink>, Error> {
    let mut reader = Reader::tagged(data, b"MODL", "MODL")?;
    let version = reader.word()?;
    let count = reader.count()?;
    reader.skip(24)?;
    if version >= 0x102 {
        let boxes = reader.count()?;
        reader.skip_items(boxes, 24)?;
        reader.skip(8)?;
    }
    if count > reader.remaining().len() / 20 {
        return Err(Error::Truncated("MODL LOD directory"));
    }
    (0..count)
        .map(|_| {
            Ok(LodLink {
                reference: reader.word()?,
                flags: reader.word()?,
                id: reader.word()?,
                min_z: f32::from_le_bytes(reader.array()?),
                max_z: f32::from_le_bytes(reader.array()?),
            })
        })
        .collect()
}
