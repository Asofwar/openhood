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
    /// The bone that takes this one's place in a mirrored pose: the other hand
    /// for a hand, the bone itself on the middle line. A Granny rig names none.
    pub opposite: Option<usize>,
    /// How a mirrored pose changes the bone, see [`mirror`].
    pub flags: u32,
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

/// Bits of [`Bone::flags`]. Only one bone of a pair carries the swaps.
pub mod mirror {
    pub const REFLECT_TRANSLATION: u32 = 1;
    pub const REFLECT_ROTATION: u32 = 1 << 1;
    pub const SWAP_TRANSLATION: u32 = 1 << 2;
    pub const SWAP_ROTATION: u32 = 1 << 3;
    pub const SWAP_SCALE: u32 = 1 << 4;
}

/// Skeleton data from a clear resource or a supported Granny container.
#[derive(Debug)]
pub struct Rig<'a> {
    pub major: u32,
    pub minor: u32,
    pub name: Cow<'a, str>,
    pub bones: Vec<Bone<'a>>,
}

/// Reads the bone table and skeleton name without requiring an IK section.
/// Use [`parse_with_ik`] when the animation needs the version-four chains.
pub fn parse(data: &[u8]) -> Result<Rig<'_>, Error> {
    read_skeleton(data).map(|(rig, _)| rig)
}

fn read_skeleton(data: &[u8]) -> Result<(Rig<'_>, Reader<'_>), Error> {
    if data.starts_with(&GRANNY_MAGIC[0]) && data.len() > GRANNY_MAGIC[0].len() {
        return granny::parse(data).map(|rig| (rig, Reader(&[])));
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
        let opposite = reader.word("opposing bone index")? as usize;
        let parent = reader.word("parent bone index")? as i32;
        let parent = match parent {
            -1 => None,
            value if value >= 0 && (value as usize) < count && value as usize != bone => {
                Some(value as usize)
            }
            _ => return Err(Error::Parent { bone, parent }),
        };
        let hash = reader.word("bone hash")?;
        let flags = reader.word("bone flags")?;
        bones.push(Bone {
            name: name.into(),
            parent,
            opposite: (opposite < count).then_some(opposite),
            flags,
            hash,
            translation,
            rotation,
            scale,
            scale_shear: None,
            inverse_bind: None,
        });
    }
    let name = reader.name("skeleton name")?;
    Ok((
        Rig {
            major,
            minor,
            name: name.into(),
            bones,
        },
        reader,
    ))
}

/// A version-four chain. All indices address the original bone table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IkChain {
    /// Joints in solver order, ending with the effector.
    pub bones: Vec<usize>,
    /// Target indices in the clip select these bones; absent entries keep their positions.
    pub info: [Option<usize>; 11],
    /// Reference bone for the bend plane.
    pub pole: Option<usize>,
    /// Local attachment used for this chain.
    pub slot: Option<usize>,
    /// Bone carrying the sampled translation and rotation of the slot offset.
    pub slot_offset: Option<usize>,
    /// Difference between the last bone to update and the first joint.
    pub span: usize,
}

/// Failure reading an IK-enabled skeleton.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum IkError {
    #[error(transparent)]
    Rig(#[from] Error),
    #[error("empty IK chain {0}")]
    EmptyChain(usize),
    #[error("invalid {field} index {index} in IK chain {chain}")]
    Bone {
        chain: usize,
        field: &'static str,
        index: u32,
    },
    #[error("invalid update span {span} in IK chain {chain}")]
    Span { chain: usize, span: usize },
    #[error("parent cycle at bone {0} while resolving IK spans")]
    Cycle(usize),
}

/// Read a skeleton and its version-four IK chains in resource order. The
/// supported older representations supply only the skeleton through this API.
pub fn parse_with_ik(data: &[u8]) -> Result<(Rig<'_>, Vec<IkChain>), IkError> {
    let (rig, mut reader) = read_skeleton(data)?;
    if rig.major != 4 {
        return Ok((rig, Vec::new()));
    }
    let count = reader.word("IK chain count")? as usize;
    // Count, eleven control indices, three attachment indices and span.
    const FIXED_WORDS: usize = 16;
    if count > reader.0.len() / (4 * FIXED_WORDS) {
        return Err(Error::Truncated("IK chain table").into());
    }
    let mut chains = Vec::with_capacity(count);
    let mut last = None;
    for chain in 0..count {
        let len = reader.word("IK joint count")? as usize;
        if len == 0 {
            return Err(IkError::EmptyChain(chain));
        }
        if len > reader.0.len() / 4 {
            return Err(Error::Truncated("IK joints").into());
        }
        let checked = |field: &'static str, index: u32| -> Result<usize, IkError> {
            if (index as usize) >= rig.bones.len() {
                return Err(IkError::Bone {
                    chain,
                    field,
                    index,
                });
            }
            Ok(index as usize)
        };
        let mut bones = Vec::with_capacity(len);
        for _ in 0..len {
            bones.push(checked("IK joint", reader.word("IK joint")?)?);
        }
        let mut optional = |field| -> Result<Option<usize>, IkError> {
            let index = reader.word(field)?;
            (index != u32::MAX)
                .then(|| checked(field, index))
                .transpose()
        };
        let mut info = [None; 11];
        for slot in &mut info {
            *slot = optional("IK info")?;
        }
        let pole = optional("IK pole")?;
        let slot = optional("IK slot")?;
        let slot_offset = optional("IK slot offset")?;
        let mut span = reader.word("IK update span")? as usize;
        let root = bones[0];
        if span == 0 {
            let ends = match &last {
                Some(ends) => ends,
                None => last.insert(last_descendants(&rig.bones)?),
            };
            span = ends[root] - root;
        } else if span >= rig.bones.len() - root {
            return Err(IkError::Span { chain, span });
        }
        chains.push(IkChain {
            bones,
            info,
            pole,
            slot,
            slot_offset,
            span,
        });
    }
    Ok((rig, chains))
}

// Visit tips in descending file order. Each ancestor's first visit records
// its highest descendant even when the file stores a child before its parent.
fn last_descendants(bones: &[Bone<'_>]) -> Result<Vec<usize>, IkError> {
    let mut last = vec![usize::MAX; bones.len()];
    for tip in (0..bones.len()).rev() {
        let mut next = Some(tip);
        while let Some(i) = next {
            if last[i] == tip {
                return Err(IkError::Cycle(i));
            }
            if last[i] != usize::MAX {
                break;
            }
            last[i] = tip;
            next = bones[i].parent;
        }
    }
    Ok(last)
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
