use std::collections::BTreeMap;

mod events;
mod mask;
pub use events::{parse_events, Attachment, EffectStart, Event, EventKind, Events};
pub use mask::parse_track_mask;

/// Failure decoding an animation section, its directory, or its keys.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("truncated {0}")]
    Truncated(&'static str),
    #[error("invalid {0}")]
    Invalid(&'static str),
    #[error("unknown clip section signature")]
    Signature,
    #[error("unsupported clip section version {0}")]
    Version(u32),
    #[error("unsupported channel encoding {0:#06x}")]
    Channel(u16),
    #[error("indexed float {0} is outside the table")]
    FloatIndex(u16),
    #[error("unknown event type {0:#010x}")]
    Event(u32),
}

/// One keyed value at an integer frame, with sparse samples allowed.
#[derive(Debug)]
pub struct Key<T> {
    pub frame: u16,
    /// Original sign and interpolation flags. Bit 7 suppresses the transition
    /// to this key when sampling.
    pub flags: u16,
    pub value: T,
}

/// A translation of zero in every frame.
pub const ZERO_TRANSLATION: u16 = 0x010b;

/// Values decoded from a single channel.
#[derive(Debug)]
pub enum Values {
    Translation(Vec<Key<[f32; 3]>>),
    /// XYZW quaternion components.
    Rotation(Vec<Key<[f32; 4]>>),
    Scalar(Vec<Key<f32>>),
    /// The resource declares a rule of this type without frame data, such as
    /// [`ZERO_TRANSLATION`].
    Unkeyed(u16),
}

/// A channel's target hash and values.
#[derive(Debug)]
pub struct Channel {
    pub joint: u32,
    pub values: Values,
}

/// Animation name, frame timing and decoded channels.
#[derive(Debug)]
pub struct Clip<'a> {
    pub name: &'a str,
    pub seconds_per_frame: f32,
    pub frame_count: u16,
    pub channels: Vec<Channel>,
}

/// One inverse kinematics chain, in the same order as the rig's chains.
#[derive(Debug, PartialEq, Eq)]
pub struct IkChain<'a> {
    /// The target's ordinal is its position in this vector.
    pub targets: Vec<IkTarget<'a>>,
}

/// A slot binding and the rig information channel used to weight it.
#[derive(Debug, PartialEq, Eq)]
pub struct IkTarget<'a> {
    /// Authored index into the chain's information bones. May differ from
    /// the position of this target in the chain's directory.
    pub index: u32,
    pub actor: &'a str,
    pub slot: &'a str,
    pub actor_hash: u32,
    pub slot_hash: u32,
}

/// Reads the optional IK table without decoding animation channels.
/// An absent table returns an empty vector. An empty chain retains its ordinal.
pub fn parse_ik_chains(data: &[u8]) -> Result<Vec<IkChain<'_>>, Error> {
    let header = records(data, 0, 1, 40, "CLIP header")?;
    if word(header, 0, "CLIP type")? != crate::types::CLIP {
        return Err(Error::Invalid("CLIP type"));
    }
    let offset = word(header, 16, "IK offset")? as usize;
    if offset == 0 {
        return Ok(Vec::new());
    }
    let start = 16usize
        .checked_add(offset)
        .ok_or(Error::Invalid("IK offset"))?;
    if start < header.len() {
        return Err(Error::Invalid("IK offset"));
    }
    // Each pointer in the wrapper is relative to its own word. The first
    // following section bounds the last target, regardless of section order.
    let mut end = data.len();
    for base in [4usize, 12, 20, 24, 36] {
        let offset = word(header, base, "CLIP section offset")? as usize;
        if offset == 0 {
            continue;
        }
        let section = base
            .checked_add(offset)
            .ok_or(Error::Invalid("CLIP section offset"))?;
        if section >= start {
            end = end.min(section);
        } else if base == 12 && start - section < word(header, 8, "clip section size")? as usize {
            return Err(Error::Invalid("IK offset"));
        }
    }
    let table = data.get(start..end).ok_or(Error::Truncated("IK table"))?;
    ik_records(table, 8, "IK chain directory")?
        .into_iter()
        .map(|chain| {
            // The first word is reserved. The target count follows it.
            let targets = ik_records(&chain[4..], 1028, "IK target directory")?
                .into_iter()
                .map(|entry| {
                    let (actor, actor_hash) = ik_name(&entry[4..516])?;
                    let (slot, slot_hash) = ik_name(&entry[516..1028])?;
                    Ok(IkTarget {
                        index: word(entry, 0, "IK target index")?,
                        actor,
                        slot,
                        actor_hash,
                        slot_hash,
                    })
                })
                .collect::<Result<_, Error>>()?;
            Ok(IkChain { targets })
        })
        .collect()
}

/// Both directories store offsets from the first offset, not the count.
/// Bound each record in physical order and return it in directory order.
fn ik_records<'a>(
    data: &'a [u8],
    minimum: usize,
    field: &'static str,
) -> Result<Vec<&'a [u8]>, Error> {
    let count = word(data, 0, field)? as usize;
    records(data, 4, count, 4 + minimum, field)?;
    let base = &data[4..];
    let mut starts = BTreeMap::new();
    for ordinal in 0..count {
        let start = word(base, ordinal * 4, field)? as usize;
        if start < count * 4 || start >= base.len() || starts.insert(start, ordinal).is_some() {
            return Err(Error::Invalid(field));
        }
    }
    let mut result = vec![&base[..0]; count];
    let mut end = base.len();
    for (start, ordinal) in starts.into_iter().rev() {
        if end - start < minimum {
            return Err(Error::Truncated(field));
        }
        result[ordinal] = &base[start..end];
        end = start;
    }
    Ok(result)
}

fn ik_name(field: &[u8]) -> Result<(&str, u32), Error> {
    let end = field
        .iter()
        .position(|&b| b == 0)
        .ok_or(Error::Invalid("IK name terminator"))?;
    let bytes = &field[..end];
    if !bytes.is_ascii() {
        return Err(Error::Invalid("IK name encoding"));
    }
    let name = std::str::from_utf8(bytes).map_err(|_| Error::Invalid("IK name encoding"))?;
    let hash = bytes.iter().fold(0x811c_9dc5_u32, |hash, byte| {
        hash.wrapping_mul(0x0100_0193) ^ u32::from(byte.to_ascii_lowercase())
    });
    Ok((name, hash))
}

/// Reads the name from the section directory without decoding frame data.
pub fn name(data: &[u8]) -> Result<&str, Error> {
    section_name(section(data)?)
}

/// Whether the clip carries the object it plays on along with its root.
pub fn moves_owner(data: &[u8]) -> Result<bool, Error> {
    Ok(word(data, 28, "clip flags")? & 2 != 0)
}

/// The file the animation was made in, as its section names it.
pub fn source_name(data: &[u8]) -> Result<&str, Error> {
    let section = section(data)?;
    let start = word(section, 44, "source name offset")? as usize;
    let tail = section.get(start..).filter(|_| start >= 48);
    let tail = tail.ok_or(Error::Invalid("source name range"))?;
    let end = tail.iter().position(|&byte| byte == 0);
    let end = end.ok_or(Error::Invalid("source name terminator"))?;
    std::str::from_utf8(&tail[..end]).map_err(|_| Error::Invalid("source name encoding"))
}

/// Actor named by the CLIP wrapper, independent of the animation name.
/// The string offset is relative to its own word, just like the IK table.
pub fn actor_hash(data: &[u8]) -> Result<Option<u32>, Error> {
    let header = records(data, 0, 1, 40, "CLIP header")?;
    if word(header, 0, "CLIP type")? != crate::types::CLIP {
        return Err(Error::Invalid("CLIP type"));
    }
    let offset = word(header, 20, "actor offset")? as usize;
    if offset == 0 {
        return Ok(None);
    }
    let start = 20usize
        .checked_add(offset)
        .ok_or(Error::Invalid("actor offset"))?;
    if start < header.len() {
        return Err(Error::Invalid("actor offset"));
    }
    let mut end = data.len();
    for base in [4usize, 12, 16, 24, 36] {
        let next = word(header, base, "CLIP section offset")? as usize;
        let next = base
            .checked_add(next)
            .ok_or(Error::Invalid("CLIP section offset"))?;
        if next >= start {
            end = end.min(next);
        }
    }
    let (name, hash) = ik_name(data.get(start..end).ok_or(Error::Truncated("actor name"))?)?;
    Ok((!name.is_empty()).then_some(hash))
}

#[test]
fn actor_role_uses_its_own_relative_string_and_respects_the_next_section() {
    let mut data = [0; 48];
    data[..4].copy_from_slice(&crate::types::CLIP.to_le_bytes());
    assert_eq!(actor_hash(&data).unwrap(), None);
    data[20..24].copy_from_slice(&20u32.to_le_bytes());
    data[24..28].copy_from_slice(&20u32.to_le_bytes());
    data[40..44].copy_from_slice(b"AbC\0");
    assert_eq!(
        actor_hash(&data).unwrap(),
        Some(crate::audio_tuning::name_hash("abc"))
    );
    data[43] = b'd';
    assert!(actor_hash(&data).is_err());
    data[20..24].copy_from_slice(&1u32.to_le_bytes());
    assert!(actor_hash(&data).is_err());
}

/// Decodes the version 2 pose and scalar channels from a CLIP resource.
pub fn parse(data: &[u8]) -> Result<Clip<'_>, Error> {
    parse_channels(data, false)
}

/// Read only the special channels that move the actor. This target is
/// independent of the root joint of a particular skeleton. A stationary
/// clip still has a duration, even when no motion channels are enabled.
pub fn parse_root_motion(data: &[u8]) -> Result<Clip<'_>, Error> {
    parse_channels(data, true)
}

fn parse_channels(data: &[u8], root_only: bool) -> Result<Clip<'_>, Error> {
    const ROOT_MOTION: u32 = 0x2af0_a8ae;
    let section = section(data)?;
    let name = section_name(section)?;
    let seconds_per_frame = float(section, 16, "frame duration")?;
    if seconds_per_frame <= 0. {
        return Err(Error::Invalid("frame duration"));
    }
    let frame_count = half(section, 20, "frame count")?;
    let count = word(section, 24, "channel count")? as usize;
    let float_count = word(section, 28, "indexed float count")? as usize;
    let directory = word(section, 32, "channel directory offset")? as usize;
    let payload = word(section, 36, "frame data offset")? as usize;
    let rules = records(section, directory, count, 20, "channel directory")?;
    let floats = records(section, payload, float_count, 4, "indexed float table")?;
    if directory < 48 || directory + rules.len() > payload {
        return Err(Error::Invalid("channel directory range"));
    }
    let frames_start = payload + floats.len();
    let motion = root_only && moves_owner(data)?;
    let mut channels = Vec::with_capacity(if root_only { 2 } else { count });
    let mut channel_ranges = BTreeMap::new();
    for rule in rules.chunks_exact(20) {
        let joint = word(rule, 4, "channel target")?;
        if root_only && (!motion || joint != ROOT_MOTION) {
            continue;
        }
        let encoding = half(rule, 18, "channel encoding")?;
        let count = half(rule, 16, "key count")? as usize;
        let values = match (encoding, count) {
            (ZERO_TRANSLATION | 0x020c | 0x0211 | 0x0709, 0) => Values::Unkeyed(encoding),
            (0x0103 | 0x0112 | 0x0214 | 0x0705, _) => {
                let offset = word(rule, 0, "channel key offset")? as usize;
                let stride = match encoding {
                    0x0103 => 10,
                    0x0112 => 8,
                    0x0214 => 12,
                    _ => 6,
                };
                let bytes = records(section, offset, count, stride, "channel keys")?;
                if offset < frames_start {
                    return Err(Error::Invalid("channel key offset"));
                }
                let end = offset + bytes.len();
                if !bytes.is_empty() {
                    if channel_ranges
                        .range(..=offset)
                        .next_back()
                        .is_some_and(|(_, &last_end)| last_end > offset)
                        || channel_ranges.range(offset..end).next().is_some()
                    {
                        return Err(Error::Invalid("overlapping channel keys"));
                    }
                    channel_ranges.insert(offset, end);
                }
                let bias = float(rule, 8, "channel bias")?;
                let scale = float(rule, 12, "channel scale")?;
                decode_channel(encoding, bytes, stride, floats, bias, scale)?
            }
            _ => return Err(Error::Channel(encoding)),
        };
        channels.push(Channel { joint, values });
    }
    Ok(Clip {
        name,
        seconds_per_frame,
        frame_count,
        channels,
    })
}

fn decode_channel(
    encoding: u16,
    bytes: &[u8],
    stride: usize,
    floats: &[u8],
    bias: f32,
    scale: f32,
) -> Result<Values, Error> {
    let decode = |signs: u16, index: usize, value: f32| {
        let value = match signs & 0x70 {
            _ if encoding == 0x0705 => value,
            flags if flags & 0x10 != 0 => 0.,
            flags if flags & 0x20 != 0 => 1.,
            0x40 => f32::from(index == 3),
            _ => value,
        };
        let signed = if signs & (1 << index) == 0 {
            value
        } else {
            -value
        };
        let decoded = signed * scale + bias;
        if decoded.is_finite() {
            Ok(decoded)
        } else {
            Err(Error::Invalid("decoded key value"))
        }
    };
    match encoding {
        0x0103 => Ok(Values::Translation(keys(bytes, stride, |frame, signs| {
            let mut values = [0.; 3];
            for (i, value) in values.iter_mut().enumerate() {
                if signs & 0x70 != 0 {
                    // Constant vectors do not reference the indexed table.
                    *value = decode(signs, i, 0.)?;
                    continue;
                }
                let index = half(frame, 4 + i * 2, "indexed component")?;
                let component = float(floats, usize::from(index) * 4, "indexed component")
                    .map_err(|error| match error {
                        Error::Truncated(_) => Error::FloatIndex(index),
                        _ => error,
                    })?;
                *value = decode(signs, i, component)?;
            }
            Ok(values)
        })?)),
        0x0112 => Ok(Values::Translation(keys(bytes, stride, |frame, signs| {
            let packed = word(frame, 4, "packed translation")?;
            let mut values = [0.; 3];
            for (i, value) in values.iter_mut().enumerate() {
                let component = ((packed >> (i * 10)) & 1023) as f32 * (1. / 1023.);
                *value = decode(signs, i, component)?;
            }
            Ok(values)
        })?)),
        0x0214 => Ok(Values::Rotation(keys(bytes, stride, |frame, signs| {
            let mut values = [0.; 4];
            for (i, value) in values.iter_mut().enumerate() {
                let component =
                    f32::from(half(frame, 4 + i * 2, "packed rotation")? & 4095) * (1. / 4095.);
                *value = decode(signs, i, component)?;
            }
            Ok(values)
        })?)),
        0x0705 => Ok(Values::Scalar(keys(bytes, stride, |frame, signs| {
            let component = f32::from(half(frame, 4, "packed scalar")?) / 65535.;
            decode(signs, 0, component)
        })?)),
        _ => Err(Error::Channel(encoding)),
    }
}

fn keys<T>(
    data: &[u8],
    stride: usize,
    decode: impl Fn(&[u8], u16) -> Result<T, Error>,
) -> Result<Vec<Key<T>>, Error> {
    let mut previous = None;
    data.chunks_exact(stride)
        .map(|bytes| {
            let frame = half(bytes, 0, "key frame index")?;
            if previous.is_some_and(|last| last >= frame) {
                return Err(Error::Invalid("key frame order"));
            }
            previous = Some(frame);
            let signs = half(bytes, 2, "key signs")?;
            Ok(Key {
                frame,
                flags: signs,
                value: decode(bytes, signs)?,
            })
        })
        .collect()
}

fn section(data: &[u8]) -> Result<&[u8], Error> {
    let size = word(data, 8, "clip section size")? as usize;
    let start = 12usize
        .checked_add(word(data, 12, "clip section offset")? as usize)
        .ok_or(Error::Invalid("clip section offset"))?;
    if start < 40 {
        return Err(Error::Invalid("clip section offset"));
    }
    let section = records(data, start, size, 1, "clip section")?;
    if !section.starts_with(b"_pilC3S_") && !section.starts_with(b"_S3Clip_") {
        return Err(Error::Signature);
    }
    let version = word(section, 8, "section version")?;
    if version != 2 {
        return Err(Error::Version(version));
    }
    Ok(section)
}

fn section_name(section: &[u8]) -> Result<&str, Error> {
    let start = word(section, 40, "clip name offset")? as usize;
    let source = word(section, 44, "source name offset")? as usize;
    let tail = section
        .get(start..source)
        .filter(|_| start >= 48)
        .ok_or(Error::Invalid("clip name range"))?;
    let end = tail
        .iter()
        .position(|&byte| byte == 0)
        .filter(|&end| end != 0)
        .ok_or(Error::Invalid("clip name terminator"))?;
    std::str::from_utf8(&tail[..end]).map_err(|_| Error::Invalid("clip name encoding"))
}

fn records<'a>(
    data: &'a [u8],
    start: usize,
    count: usize,
    width: usize,
    field: &'static str,
) -> Result<&'a [u8], Error> {
    let len = count.checked_mul(width).ok_or(Error::Truncated(field))?;
    data.get(start..)
        .and_then(|tail| tail.get(..len))
        .ok_or(Error::Truncated(field))
}

fn word(data: &[u8], offset: usize, field: &'static str) -> Result<u32, Error> {
    let word = data
        .get(offset..)
        .and_then(|tail| tail.first_chunk())
        .ok_or(Error::Truncated(field))?;
    Ok(u32::from_le_bytes(*word))
}

fn half(data: &[u8], offset: usize, field: &'static str) -> Result<u16, Error> {
    let word = data
        .get(offset..)
        .and_then(|tail| tail.first_chunk())
        .ok_or(Error::Truncated(field))?;
    Ok(u16::from_le_bytes(*word))
}

fn float(data: &[u8], offset: usize, field: &'static str) -> Result<f32, Error> {
    let value = f32::from_bits(word(data, offset, field)?);
    if value.is_finite() {
        Ok(value)
    } else {
        Err(Error::Invalid(field))
    }
}
