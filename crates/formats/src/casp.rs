use oh_dbpf::Tgi;

/// Structural failures in the CAS part record.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("truncated {0}")]
    Truncated(&'static str),
    #[error("unsupported CASP version {0:#x}")]
    Version(u32),
    #[error("invalid {0}")]
    Invalid(&'static str),
    #[error("{role:?} key index {index} exceeds table of {count} keys")]
    KeyIndex { role: Role, index: u8, count: usize },
}

/// Raw clothing category, including values unknown to the inspector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Category(pub u32);

impl Category {
    /// Community name of a confirmed category.
    pub fn name(self) -> Option<&'static str> {
        const NAMES: &[&str] = &[
            "None",
            "Hair",
            "Scalp",
            "Face",
            "Body",
            "Top",
            "Bottom",
            "Shoes",
            "Accessory",
            "Necklace",
            "NoseRing",
            "Earrings",
            "Glasses",
            "Bracelets",
            "LeftRing",
            "RightRing",
            "Beard",
            "Lipstick",
            "Eyeshadow",
            "Eyeliner",
            "Blush",
            "Makeup",
            "Eyebrow",
            "EyeColor",
            "Glove",
            "Socks",
            "Mascara",
            "Moles",
            "Freckles",
            "Weathering",
            "LeftEarring",
            "RightEarring",
            "ArmBand",
            "Tattoo",
            "TattooTemplate",
            "Dental",
            "LeftGarter",
            "RightGarter",
            "BirthMark",
            "ChestHair",
            "StomachHair",
            "LowerBackHair",
            "UpperBackHair",
            "FullBackHair",
            "ForearmHair",
            "CalfHair",
            "FootHair",
            "PetBody",
            "PetTail",
            "PetEars",
            "PetMane",
            "PetCollar",
            "PetSaddle",
            "PeltLayer",
            "BasePeltLayer",
            "PetHooves",
            "PetHorn",
            "PetBlanket",
            "PetBreastCollar",
            "PetBeard",
        ];
        NAMES.get(self.0 as usize).copied()
    }
}

/// Field in which a resource reference occurs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    Naked,
    Parent,
    Fat,
    Fit,
    Thin,
    Special,
    Visual,
    Diffuse,
    Specular,
    SecondaryDiffuse,
    SecondarySpecular,
    BoneDelta,
}

impl Role {
    /// Whether a key type has been identified for this use.
    pub fn recognizes(self, type_id: u32) -> bool {
        use crate::types;
        match self {
            Self::Naked | Self::Parent => type_id == types::CASP,
            Self::Fat | Self::Fit | Self::Thin | Self::Special => type_id == types::BLEND_INFO,
            Self::Visual => matches!(type_id, types::VPXY | types::GEOM),
            Self::Diffuse | Self::Specular | Self::SecondaryDiffuse | Self::SecondarySpecular => {
                matches!(
                    type_id,
                    types::TXTC | types::DDS | types::ADS | types::IMAG_PNG
                )
            }
            Self::BoneDelta => type_id == types::BONE_DELTA,
        }
    }
}

/// One reference slot and its checked table key, if present.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Link {
    pub role: Role,
    pub target: Option<Tgi>,
}

/// Embedded material preset as little-endian UTF-16 bytes.
#[derive(Debug)]
pub struct Preset<'a> {
    pub xml_utf16le: &'a [u8],
    pub marker: u32,
}

/// Geometry settings for one asset in a detail level.
#[derive(Debug)]
pub struct LodAsset {
    pub sorting: u32,
    pub specular: u32,
    pub shadow: u32,
}

/// A detail level and its texture and geometry flags.
#[derive(Debug)]
pub struct Lod {
    pub level: u8,
    pub texture_flags: u32,
    pub assets: Vec<LodAsset>,
}

/// Parsed CAS metadata with original flag words and borrowed preset data.
#[derive(Debug)]
pub struct CasPart<'a> {
    pub version: u32,
    pub category: Category,
    pub applicability: u32,
    pub data_flags: u32,
    pub clothing_flags: u32,
    pub overlay_priority: u32,
    pub sort_priority: f32,
    pub name_utf16be: &'a [u8],
    pub shoe_material_utf16be: &'a [u8],
    pub presets: Vec<Preset<'a>>,
    pub lods: Vec<Lod>,
    pub links: Vec<Link>,
    /// The whole key table, with the keys no slot of this reader points to.
    pub keys: Vec<Tgi>,
}

/// Reads a PC CASP resource and validates all its key indices.
pub fn parse(data: &[u8]) -> Result<CasPart<'_>, Error> {
    let mut header = Reader(data, "CASP header");
    let version = header.word()?;
    if version != 18 {
        return Err(Error::Version(version));
    }
    let offset = header.word()? as usize;
    let (body, table) = header
        .0
        .split_at_checked(offset)
        .ok_or(Error::Truncated("CASP key table offset"))?;
    let mut table = Reader(table, "CASP key table");
    let key_count = usize::from(table.byte()?);
    if table.0.len() != key_count * 16 {
        return Err(if table.0.len() < key_count * 16 {
            Error::Truncated("CASP key table")
        } else {
            Error::Invalid("CASP key table size")
        });
    }
    let mut keys = Vec::with_capacity(key_count);
    for _ in 0..key_count {
        keys.push(Tgi {
            instance: u64::from_le_bytes(table.array()?),
            group: table.word()?,
            type_id: table.word()?,
        });
    }

    let mut body = Reader(body, "CASP body");
    let preset_count = body.word()? as usize;
    let mut presets = Vec::new();
    for _ in 0..preset_count {
        let units = body.word()? as usize;
        let width = units
            .checked_mul(2)
            .ok_or(Error::Invalid("CASP preset length"))?;
        presets.push(Preset {
            xml_utf16le: body.take(width)?,
            marker: body.word()?,
        });
    }
    let name_utf16be = body.string_bytes()?;
    let sort_priority = f32::from_bits(body.word()?);
    body.byte()?; // Reserved byte.
    let category = Category(body.word()?);
    let data_flags = body.word()?;
    let applicability = body.word()?;
    let clothing_flags = body.word()?;
    let mut links = Vec::new();
    use Role::*;
    for role in [Naked, Parent, Fat, Fit, Thin, Special] {
        links.push(reference(&keys, role, body.byte()?)?);
    }
    let overlay_priority = body.word()?;
    read_links(&mut body, &keys, Visual, &mut links)?;
    let mut lods = Vec::new();
    for _ in 0..body.byte()? {
        let level = body.byte()?;
        let texture_flags = body.word()?;
        let asset_count = body.byte()?;
        let mut assets = Vec::new();
        for _ in 0..asset_count {
            assets.push(LodAsset {
                sorting: body.word()?,
                specular: body.word()?,
                shadow: body.word()?,
            });
        }
        lods.push(Lod {
            level,
            texture_flags,
            assets,
        });
    }
    for role in [
        Diffuse,
        Specular,
        SecondaryDiffuse,
        SecondarySpecular,
        BoneDelta,
    ] {
        read_links(&mut body, &keys, role, &mut links)?;
    }
    let shoe_material_utf16be = body.string_bytes()?;
    if !body.0.is_empty() {
        return Err(Error::Invalid("CASP body size"));
    }
    Ok(CasPart {
        version,
        category,
        applicability,
        data_flags,
        clothing_flags,
        overlay_priority,
        sort_priority,
        name_utf16be,
        shoe_material_utf16be,
        presets,
        lods,
        links,
        keys,
    })
}

fn read_links(
    body: &mut Reader<'_>,
    keys: &[Tgi],
    role: Role,
    links: &mut Vec<Link>,
) -> Result<(), Error> {
    let count = usize::from(body.byte()?);
    for &index in body.take(count)? {
        links.push(reference(keys, role, index)?);
    }
    Ok(())
}

fn reference(keys: &[Tgi], role: Role, index: u8) -> Result<Link, Error> {
    let target = if index == u8::MAX {
        None
    } else {
        let key = *keys.get(usize::from(index)).ok_or(Error::KeyIndex {
            role,
            index,
            count: keys.len(),
        })?;
        (key != (Tgi {
            type_id: 0,
            group: 0,
            instance: 0,
        }))
        .then_some(key)
    };
    Ok(Link { role, target })
}

struct Reader<'a>(&'a [u8], &'static str);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], Error> {
        let (bytes, rest) = self
            .0
            .split_at_checked(count)
            .ok_or(Error::Truncated(self.1))?;
        self.0 = rest;
        Ok(bytes)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        let (bytes, rest) = self.0.split_first_chunk().ok_or(Error::Truncated(self.1))?;
        self.0 = rest;
        Ok(*bytes)
    }

    fn word(&mut self) -> Result<u32, Error> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    fn byte(&mut self) -> Result<u8, Error> {
        Ok(self.array::<1>()?[0])
    }

    fn string_bytes(&mut self) -> Result<&'a [u8], Error> {
        let mut length = 0usize;
        for shift in (0..=28).step_by(7) {
            let byte = self.byte()?;
            if shift == 28 && byte > 7 {
                break;
            }
            length |= usize::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 && length % 2 == 0 {
                return self.take(length);
            }
            if byte & 0x80 == 0 {
                break;
            }
        }
        Err(Error::Invalid("CASP UTF-16 byte length"))
    }
}
