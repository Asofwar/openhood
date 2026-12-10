use std::{borrow::Cow, str};

mod granny;
mod oodle1;

const GRANNY_MAGIC: [[u8; 16]; 5] = [
    0xb867b0caf86db10f84728c7e5e19001eu128.to_be_bytes(),
    0x29de6cc0baa4532b25f5b7a5f666e2eeu128.to_be_bytes(),
    0x0e1195b56aa5b54beb2828502578b304u128.to_be_bytes(),
    0xe59b495e6f631f141e13eba990beedc4u128.to_be_bytes(),
    0x3195d4e320dc4f62cc36d03ab182ff89u128.to_be_bytes(),
];

/// Failure reading the clear skeleton fields of a rig.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("legacy Granny container")]
    LegacyGranny,
    #[error("invalid Granny rig {0}")]
    GrannyData(&'static str),
    #[error("unsupported Granny compression {0}")]
    GrannyCompression(u32),
    #[error("legacy rig wrapper")]
    LegacyWrapper,
    #[error("unsupported rig major version {0}")]
    Version(u32),
    #[error("unsupported rig version {major}.{minor}")]
    Minor { major: u32, minor: u32 },
    #[error("truncated {0}")]
    Truncated(&'static str),
    #[error("invalid UTF-8 in {0}")]
    Name(&'static str),
    #[error("invalid parent index {parent} for bone {bone}")]
    Parent { bone: usize, parent: i32 },
    #[error("invalid local transform for bone {0}")]
    Transform(usize),
}

/// A bone's identifier and parent-relative rest transform in resource coordinates.
#[derive(Debug, PartialEq)]
pub struct Bone<'a> {
    pub name: Cow<'a, str>,
    /// Index into the original bone table. A root stores no parent.
    pub parent: Option<usize>,
    /// Stored identifier used by GEOM skinning palettes.
    pub hash: u32,
    pub translation: [f32; 3],
    /// Quaternion in XYZW order.
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
    /// Full row-major scale and shear matrix for Granny rigs.
    pub scale_shear: Option<[[f32; 3]; 3]>,
    /// The authored column-major inverse model-space bind matrix.
    pub inverse_bind: Option<[[f32; 4]; 4]>,
}

/// Skeleton data from a clear resource or a supported Granny container.
#[derive(Debug)]
pub struct Rig<'a> {
    pub major: u32,
    pub minor: u32,
    pub name: Cow<'a, str>,
    pub bones: Vec<Bone<'a>>,
}

/// Reads the bone table and skeleton name. The optional IK data is outside this
/// reader's scope. An animation consumer validates the complete joint graph.
pub fn parse(data: &[u8]) -> Result<Rig<'_>, Error> {
    if data.starts_with(&GRANNY_MAGIC[0]) && data.len() > GRANNY_MAGIC[0].len() {
        return granny::parse(data);
    }
    if GRANNY_MAGIC.iter().any(|magic| data.starts_with(magic)) {
        return Err(Error::LegacyGranny);
    }
    let mut reader = Reader(data);
    let major = reader.word("rig version")?;
    match major {
        3 | 4 => {}
        crate::types::RIG => return Err(Error::LegacyWrapper),
        _ => return Err(Error::Version(major)),
    }
    let minor = reader.word("rig minor version")?;
    if !matches!(minor, 1 | 2) {
        return Err(Error::Minor { major, minor });
    }
    let count = reader.word("bone count")? as usize;
    if count > reader.0.len().saturating_sub(4) / 60 {
        return Err(Error::Truncated("bone table"));
    }
    let mut bones = Vec::with_capacity(count);
    for bone in 0..count {
        let translation = reader.floats::<3>()?;
        let rotation = reader.floats::<4>()?;
        let scale = reader.floats::<3>()?;
        if translation
            .iter()
            .chain(&rotation)
            .chain(&scale)
            .any(|x| !x.is_finite())
            || rotation == [0.; 4]
        {
            return Err(Error::Transform(bone));
        }
        let name = reader.name("bone name")?;
        reader.word("opposing bone index")?;
        let parent = reader.word("parent bone index")? as i32;
        let parent = match parent {
            -1 => None,
            value if value >= 0 && (value as usize) < count && value as usize != bone => {
                Some(value as usize)
            }
            _ => return Err(Error::Parent { bone, parent }),
        };
        let hash = reader.word("bone hash")?;
        reader.word("bone flags")?;
        bones.push(Bone {
            name: name.into(),
            parent,
            hash,
            translation,
            rotation,
            scale,
            scale_shear: None,
            inverse_bind: None,
        });
    }
    let name = reader.name("skeleton name")?;
    Ok(Rig {
        major,
        minor,
        name: name.into(),
        bones,
    })
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn word(&mut self, field: &'static str) -> Result<u32, Error> {
        let (word, rest) = self.0.split_first_chunk().ok_or(Error::Truncated(field))?;
        self.0 = rest;
        Ok(u32::from_le_bytes(*word))
    }

    fn floats<const N: usize>(&mut self) -> Result<[f32; N], Error> {
        let mut values = [0.; N];
        for value in &mut values {
            *value = f32::from_bits(self.word("local transform")?);
        }
        Ok(values)
    }

    fn name(&mut self, field: &'static str) -> Result<&'a str, Error> {
        let count = self.word(field)? as usize;
        let (name, rest) = self
            .0
            .split_at_checked(count)
            .ok_or(Error::Truncated(field))?;
        self.0 = rest;
        str::from_utf8(name).map_err(|_| Error::Name(field))
    }
}
