use oh_dbpf::Tgi;

use crate::rcol::{self, reader::Reader};

mod hsv;
pub use hsv::HsvVolume;
mod comp;
mod complate;
mod encode;
mod pattern;
mod pelt;
pub use comp::{parse_comp, CompNode};
pub use complate::{parse_complate, Complate, Pattern, PatternSlot};
pub use encode::{encode_lot_step, encode_recipe};
pub use pattern::{parse_pattern_paint, PatternColor, PatternPaint};
pub use pelt::{MarkingPlacement, PeltPaint};

/// Unconfirmed layout, unsupported property encoding or invalid reference.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("unsupported {kind} version {version}")]
    Version { kind: &'static str, version: u32 },
    #[error("TXTC property {property:#010x} has unknown encoding {encoding:#04x}")]
    Property { property: u32, encoding: u8 },
    #[error("invalid {0}")]
    Invalid(&'static str),
    #[error("empty material placeholder")]
    Placeholder,
    #[error(transparent)]
    Input(#[from] rcol::Error),
}

/// A TGI property in an ordered compositor step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PropertyReference {
    pub property: u32,
    pub key: Option<Tgi>,
}

/// One ordered step, including identifiers without a known interpretation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub id: Option<u32>,
    pub references: Vec<PropertyReference>,
    /// Non-reference parameters in serialized order.
    pub parameters: Vec<StepParameter>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepParameter {
    pub property: u32,
    pub encoding: u8,
    /// The serialized value, excluding its variable-length size field when present.
    pub value: Vec<u8>,
}

/// An inline recipe and the key used to address it in its parent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmbeddedRecipe {
    pub key: Option<Tgi>,
    pub recipe: Recipe,
}

/// A diagnosed texture recipe. Its operation sequence is kept in source order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recipe {
    pub version: u32,
    pub pattern_size: u32,
    pub part_type: u32,
    pub steps: Vec<Step>,
    pub embedded: Vec<EmbeddedRecipe>,
}

/// Reads a standalone texture recipe and its embedded recipes without executing any ops.
pub fn parse_recipe(data: &[u8]) -> Result<Recipe, Error> {
    read_recipe(data, 0, None)
}

fn read_recipe(data: &[u8], depth: u8, parent_keys: Option<&[Tgi]>) -> Result<Recipe, Error> {
    if data == [0] {
        return Err(Error::Placeholder);
    }
    if depth >= 32 {
        return Err(Error::Invalid("TXTC nesting depth"));
    }
    let mut header = Reader::new(data, "TXTC header");
    let version = header.word()?;
    if !(1..=8).contains(&version) {
        return Err(Error::Version {
            kind: "TXTC",
            version,
        });
    }
    let (mut body, local_keys) = if version >= 6 {
        let body_bytes = header.count()?;
        let body = Reader::new(header.take(body_bytes)?, "TXTC body");
        let count = usize::from(byte(&mut header)?);
        (body, table(header, count, inline_key)?)
    } else {
        (header, Vec::new())
    };
    let indexed = version >= 6 || parent_keys.is_some();
    let keys = parent_keys.unwrap_or(&local_keys);
    let mut embedded = Vec::new();
    if version >= 7 {
        for _ in 0..byte(&mut body)? {
            let index = byte(&mut body)?;
            let length = body.count()?;
            if length == 0 {
                continue;
            }
            let key = short_key(keys, index)?;
            let size = length
                .checked_sub(3)
                .ok_or(Error::Invalid("TXTC embedded size"))?;
            let recipe = read_recipe(body.take(size)?, depth + 1, Some(keys))?;
            embedded.push(EmbeddedRecipe { key, recipe });
            body.skip(3)?;
        }
    }
    let pattern_size = if version >= 3 { body.word()? } else { 0 };
    let part_type = if version >= 4 { body.word()? } else { 0 };
    if version >= 5 {
        body.skip(1)?;
    }
    let count = body.count()?;
    if count > 64 {
        return Err(Error::Invalid("TXTC step count"));
    }
    // Precompiled step handles require an owning runtime. A standalone
    // byte stream carries the portable property form of the steps.
    if version >= 8 && byte(&mut body)? != 0 {
        return Err(Error::Invalid("TXTC precompiled steps"));
    }
    let mut steps = Vec::with_capacity(count);
    for _ in 0..count {
        steps.push(read_step(&mut body, |reader| {
            if indexed {
                short_key(keys, byte(reader)?)
            } else {
                let key = inline_key(reader)?;
                Ok((key.type_id != 0).then_some(key))
            }
        })?);
    }
    if matches!(version, 2 | 3) {
        read_legacy_names(&mut body)?;
    }
    if !body.remaining().is_empty() {
        return Err(Error::Invalid("TXTC body size"));
    }
    Ok(Recipe {
        version,
        pattern_size,
        part_type,
        steps,
        embedded,
    })
}

fn inline_key(reader: &mut Reader<'_>) -> Result<Tgi, Error> {
    Ok(Tgi {
        instance: u64::from_le_bytes(reader.array()?),
        group: reader.word()?,
        type_id: reader.word()?,
    })
}

fn read_legacy_names(body: &mut Reader<'_>) -> Result<(), Error> {
    let mut length = usize::from(u16::from_le_bytes(body.array()?));
    if length == 0 {
        return Ok(());
    }
    loop {
        body.skip(length)?;
        if u64::from_le_bytes(body.array()?) == 0 {
            return Ok(());
        }
        length = usize::from(u16::from_le_bytes(body.array()?));
    }
}

fn scalar_size(property: u32, encoding: u8) -> Result<usize, Error> {
    Ok(match encoding {
        0 | 1 | 5 => 1,
        2 | 6 => 2,
        3 | 7 | 9 => 4,
        4 | 8 => 8,
        10 | 11 => 16,
        _ => return Err(Error::Property { property, encoding }),
    })
}

pub(crate) fn read_step(
    body: &mut Reader<'_>,
    mut read_key: impl FnMut(&mut Reader<'_>) -> Result<Option<Tgi>, Error>,
) -> Result<Step, Error> {
    let mut result = Step {
        id: None,
        references: Vec::new(),
        parameters: Vec::new(),
    };
    loop {
        let property = body.word()?;
        if property == 0 {
            return Ok(result);
        }
        if byte(body)? != 0 {
            // A deleted property has neither an encoding nor a payload.
            continue;
        }
        let encoding = byte(body)?;
        let length = match encoding {
            12 => {
                result.references.push(PropertyReference {
                    property,
                    key: read_key(body)?,
                });
                continue;
            }
            13 => usize::from(u16::from_le_bytes(body.array()?)),
            _ => scalar_size(property, encoding)?,
        };
        let value = body.take(length)?;
        if encoding == 7 && property == 0x6877_20a6 {
            result.id = Some(u32::from_le_bytes([value[0], value[1], value[2], value[3]]));
        } else {
            result.parameters.push(StepParameter {
                property,
                encoding,
                value: value.to_vec(),
            });
        }
    }
}

/// Texture slots for one applicability mask and map region.
#[derive(Debug)]
pub struct ToneMaps {
    pub applicability: u32,
    pub region: u32,
    /// Specular, dark detail, light detail, normal, overlay, muscle and cleavage.
    pub keys: [Option<Tgi>; 7],
}

/// One shader record in file order. Multiple records can share the same
/// applicability flags even if they are separated by another group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToneColor {
    pub applicability: u32,
    pub shader: [u32; 3],
    pub genetic: bool,
}

/// Skin tone references without shader interpretation.
#[derive(Debug)]
pub struct Tone {
    pub version: u32,
    pub ramp: Option<Tgi>,
    pub subsurface_ramp: Option<Tgi>,
    pub colors: Vec<ToneColor>,
    pub maps: Vec<ToneMaps>,
    pub dominant: bool,
}

/// Texture regions in a TONE record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u32)]
pub enum SkinRegion {
    Scalp = 2,
    Face = 4,
    Body = 8,
}

impl Tone {
    /// Selects the most specific entry covering the outfit's age, gender and species.
    pub fn maps_for(
        &self,
        region: SkinRegion,
        age: u32,
        gender: u32,
        species: u32,
    ) -> Option<&ToneMaps> {
        const AGE_MASK: u32 = 0x7f;
        const GENDER_MASK: u32 = 0x3000;
        const SPECIES_MASK: u32 = 0x0001_0f00;
        self.maps
            .iter()
            .filter(|map| {
                map.region == region as u32
                    && map.applicability & AGE_MASK & age != 0
                    && map.applicability & GENDER_MASK & gender != 0
                    && map.applicability & SPECIES_MASK == species
            })
            .min_by_key(|map| (map.applicability & (AGE_MASK | GENDER_MASK)).count_ones())
    }
}

/// Read PC skin tones. Version 2 uses inline instance/group/type keys.
/// The later formats index a trailing type/group/instance directory.
pub fn parse_tone(data: &[u8]) -> Result<Tone, Error> {
    if data == [0] {
        return Err(Error::Placeholder);
    }
    let mut header = Reader::new(data, "TONE header");
    let version = header.word()?;
    if !(2..=6).contains(&version) {
        return Err(Error::Version {
            kind: "TONE",
            version,
        });
    }
    let slots = usize::try_from(version + 1).expect("TONE version").max(4);
    let (mut body, keys) = if version == 2 {
        (header, Vec::new())
    } else {
        let offset = header.count()?;
        let size = header.count()?;
        let size_before_table = offset
            .checked_sub(4)
            .ok_or(Error::Invalid("TONE table offset"))?;
        let body = Reader::new(header.take(size_before_table)?, "TONE body");
        if header.remaining().len() != size {
            return Err(Error::Invalid("TONE table size"));
        }
        let count = header.count()?;
        let keys = table(header, count, |reader| {
            Ok(Tgi {
                type_id: reader.word()?,
                group: reader.word()?,
                instance: u64::from_le_bytes(reader.array()?),
            })
        })?;
        (body, keys)
    };
    let shaders = body.count()?;
    if shaders > body.remaining().len() / 17 {
        return Err(Error::Invalid("TONE color count"));
    }
    let mut colors = Vec::with_capacity(shaders);
    for _ in 0..shaders {
        colors.push(ToneColor {
            applicability: body.word()?,
            shader: [body.word()?, body.word()?, body.word()?],
            genetic: byte(&mut body)? != 0,
        });
    }
    let texture_key = |r: &mut Reader<'_>| -> Result<Option<Tgi>, Error> {
        if version == 2 {
            let key = inline_key(r)?;
            Ok((key.type_id != 0).then_some(key))
        } else {
            lookup(&keys, r.word()?, u32::MAX)
        }
    };
    let ramp = texture_key(&mut body)?;
    let subsurface_ramp = texture_key(&mut body)?;
    let mut maps = Vec::new();
    for _ in 0..body.count()? {
        let applicability = body.word()?;
        let region = body.word()?;
        let mut textures = [None; 7];
        for texture in &mut textures[..slots] {
            *texture = texture_key(&mut body)?;
        }
        maps.push(ToneMaps {
            applicability,
            region,
            keys: textures,
        });
    }
    let dominant = byte(&mut body)? != 0;
    if !body.remaining().is_empty() {
        return Err(Error::Invalid("TONE body size"));
    }
    Ok(Tone {
        version,
        ramp,
        subsurface_ramp,
        colors,
        maps,
        dominant,
    })
}

fn table(
    mut reader: Reader<'_>,
    count: usize,
    read: impl Fn(&mut Reader<'_>) -> Result<Tgi, Error>,
) -> Result<Vec<Tgi>, Error> {
    if count.checked_mul(16) != Some(reader.remaining().len()) {
        return Err(Error::Invalid("material key count"));
    }
    (0..count).map(|_| read(&mut reader)).collect()
}

fn byte(reader: &mut Reader<'_>) -> Result<u8, Error> {
    Ok(reader.array::<1>()?[0])
}

fn short_key(keys: &[Tgi], index: u8) -> Result<Option<Tgi>, Error> {
    lookup(keys, u32::from(index), u32::from(u8::MAX))
}

fn lookup(keys: &[Tgi], index: u32, sentinel: u32) -> Result<Option<Tgi>, Error> {
    if index == sentinel || (index == 0 && keys.is_empty()) {
        return Ok(None);
    }
    let key = *keys
        .get(index as usize)
        .ok_or(Error::Invalid("material key index"))?;
    Ok((key.type_id != 0).then_some(key))
}
