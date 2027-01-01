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

/// How close the camera comes before the original fades a model.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FadeRange {
    /// From this many metres on.
    From(f32),
    /// By the setting for rabbit holes.
    RabbitHole,
    /// By the setting for objects.
    Object,
    /// Not named. Only some kinds of models fade without it.
    Unset,
}

/// How a model fades in front of the camera.
#[derive(Debug, Clone, PartialEq)]
pub struct CameraFade {
    pub range: FadeRange,
    /// Lowest and highest corner of the model. Farther from it than the range
    /// nothing fades.
    pub bounds: [[f32; 3]; 2],
    /// The boxes the distance is measured to, in the space of the model.
    pub boxes: Vec<[[f32; 3]; 2]>,
}

/// Reads how the model of a MODL block fades in front of the camera.
pub fn camera_fade(data: &[u8]) -> Result<CameraFade, Error> {
    fn corners(reader: &mut Reader<'_>) -> Result<[[f32; 3]; 2], Error> {
        let mut corners = [[0.; 3]; 2];
        for value in corners.as_flattened_mut() {
            *value = f32::from_le_bytes(reader.array()?);
        }
        Ok(corners)
    }
    let mut reader = Reader::tagged(data, b"MODL", "MODL")?;
    let version = reader.word()?;
    reader.skip(4)?;
    let bounds = corners(&mut reader)?;
    if version < 0x102 {
        return Ok(CameraFade {
            range: FadeRange::Unset,
            bounds,
            boxes: vec![bounds],
        });
    }
    let count = reader.count()?;
    if count > reader.remaining().len() / 24 {
        return Err(Error::Truncated("MODL boxes"));
    }
    let mut boxes = (0..count)
        .map(|_| corners(&mut reader))
        .collect::<Result<Vec<_>, _>>()?;
    let range = match reader.word()? {
        1 => FadeRange::From(f32::from_le_bytes(reader.array()?)),
        2 => FadeRange::RabbitHole,
        3 => FadeRange::Object,
        _ => FadeRange::Unset,
    };
    if boxes.is_empty() {
        boxes.push(bounds);
    }
    Ok(CameraFade {
        range,
        bounds,
        boxes,
    })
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
