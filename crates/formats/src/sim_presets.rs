use oh_dbpf::Tgi;
use std::{collections::BTreeMap, ops::Range, sync::Arc};

use crate::{
    character_materials,
    property_stream::{self, Properties},
    types,
};

mod builder;
pub use builder::{BuilderOutfit, BuilderPart};

/// Failure while reading a dependency-bearing record.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("unsupported {format} version {version:#x}")]
    Version { format: &'static str, version: u32 },
    #[error("truncated {0}")]
    Truncated(&'static str),
    #[error("invalid {0}")]
    Invalid(&'static str),
    #[error("SIMO {field} index {index} outside a table of {count} keys")]
    KeyIndex {
        field: &'static str,
        index: usize,
        count: usize,
    },
}

/// A definition's declared keys. The appearance property stream is opaque.
#[derive(Debug)]
pub struct Definition {
    pub version: u16,
    pub dependencies: Vec<Tgi>,
}

/// Value of the Everyday category in a definition's outfit map.
pub const EVERYDAY_OUTFIT: u32 = 2;

/// A selected outfit category and its SIMO keys in serialized order.
#[derive(Debug, PartialEq, Eq)]
pub struct OutfitCategory {
    pub category: u32,
    pub outfits: Vec<Tgi>,
}

/// An ordered CAS part slot and the pairs of material resources assigned to it.
#[derive(Debug)]
pub struct OutfitPart {
    pub key: Option<Tgi>,
    pub category: Option<u32>,
    pub material_pairs: Vec<[Option<Tgi>; 2]>,
}

/// An outfit's typed part slots and resource keys.
#[derive(Debug)]
pub struct Outfit {
    pub version: u32,
    pub uniform_components: u64,
    pub appearance: Appearance,
    pub parts: Vec<OutfitPart>,
    pub face_blends: Vec<FaceBlend>,
    pub xml: Vec<OutfitXml>,
    /// Compiled presets in serialized order; saved outfits use these instead of XML.
    pub binary_presets: Vec<BinaryPreset>,
    /// Compiled material references count empty entries, unlike dependencies.
    pub preset_keys: Vec<Option<Tgi>>,
    pub dependencies: Vec<Tgi>,
}

impl Outfit {
    /// Look up the original XML slot even if other slots use compiled materials.
    pub fn xml_preset(&self, part_index: usize) -> Option<&OutfitXml> {
        self.xml.iter().find(|slot| slot.part_index == part_index)
    }

    /// Serialize a compiled slot in the outfit's original preset order.
    /// Missing, text and empty slots have no compiled material. The outfit's
    /// own key table takes precedence over any keys stored after the block.
    pub fn compiled_preset_xml(&self, index: usize) -> Result<Option<Vec<u16>>, Error> {
        let Some(slot) = self
            .binary_presets
            .iter()
            .find(|slot| slot.part_index == index)
        else {
            return Ok(None);
        };
        crate::objd::compiled_preset_xml(&slot.data, &self.preset_keys)
            .map_err(|_| Error::Invalid("SIMO binary material"))
    }

    /// A complete slot list may mix binary and XML after editing one part.
    pub fn material(
        &self,
        index: usize,
    ) -> Option<Result<Option<character_materials::Complate>, character_materials::Error>> {
        if self.xml.len() + self.binary_presets.len() != self.parts.len() {
            return None;
        }
        if let Some(slot) = if self.binary_presets.is_empty() {
            self.xml.get(index)
        } else {
            self.xml_preset(index)
        } {
            return Some(character_materials::parse_complate(&slot.xml_utf16le));
        }
        let preset = if self.xml.is_empty() {
            self.binary_presets.get(index)?
        } else {
            self.binary_presets
                .iter()
                .find(|slot| slot.part_index == index)?
        };
        if !preset.key_records.is_empty() {
            return Some(Err(character_materials::Error::Invalid(
                "SIMO local material keys",
            )));
        }
        Some(
            crate::objd::parse_sim_material(&preset.data, &self.preset_keys)
                .map_err(|_| character_materials::Error::Invalid("SIMO binary material")),
        )
    }
}

/// The fixed appearance fields in an outfit header.
#[derive(Debug)]
pub struct Appearance {
    pub age: u32,
    pub gender: u32,
    pub species: Option<u32>,
    /// Slider values for the heavy, fit and thin body blends respectively.
    pub body_weights: Option<[f32; 3]>,
    pub morph_d: Option<f32>,
    pub skin_tone: Option<Tgi>,
    pub skin_tone_position: Option<f32>,
    pub hair_tone: Option<Tgi>,
    /// The three ARGB color words stored by newer outfit versions.
    pub hair_colors: Option<[u32; 3]>,
    pub muscle: Option<f32>,
    pub breast: Option<f32>,
    pub num_curls: Option<f32>,
    pub curl_pixel_radius: Option<f32>,
    pub fur_map: Option<Tgi>,
}

impl Appearance {
    /// The packed flags used by SimOutfit queries and portrait requests.
    /// Old outfits can encode a human with a legacy species word. An
    /// explicit zero is distinct and must survive the conversion.
    pub fn age_gender_species(&self) -> u32 {
        let species = match self.species {
            None | Some(0x10000) => 0x100,
            Some(value) => value,
        };
        let age_gender = (self.age & 0x7f) | (self.gender & 0x307f);
        (age_gender | species) & 0xff7f
    }
}

/// A weighted facial appearance resource referenced by the outfit.
#[derive(Debug)]
pub struct FaceBlend {
    pub key: Option<Tgi>,
    pub weight: f32,
}

/// An embedded UTF-16LE material preset.
#[derive(Debug)]
pub struct OutfitXml {
    /// Slot in the combined list of text and compiled presets.
    pub part_index: usize,
    /// Raw prefix byte; zero selects the XML form.
    pub marker: u8,
    pub xml_utf16le: Vec<u8>,
}

/// Marker of the compiled preset form.
const BINARY_PRESET: u16 = 0x42;

/// A version 15 or later compiled material preset (nonzero prefix byte).
#[derive(Debug)]
pub struct BinaryPreset {
    /// Slot in the combined list of text and compiled presets.
    pub part_index: usize,
    pub marker: u8,
    /// Property block, starting with its own u32 format word.
    pub data: Vec<u8>,
    /// Raw 16-byte key records that follow the block. Their field order is
    /// unconfirmed because no observed preset stores any.
    pub key_records: Vec<[u8; 16]>,
}

/// Reads the IGT directory of a version 3 or 4 definition without decoding its payload.
pub fn parse_sime(data: &[u8]) -> Result<Definition, Error> {
    let (version, mut table, _) = sime_header(data)?;
    let count = table.0.len() / 16;
    let mut dependencies = Vec::new();
    for _ in 0..count {
        dependencies.extend(table.igt()?);
    }
    Ok(Definition {
        version,
        dependencies,
    })
}

fn sime_header(data: &[u8]) -> Result<(u16, Reader<'_>, Reader<'_>), Error> {
    let mut reader = Reader(data, "SIME directory");
    let version = reader.short()?;
    if !matches!(version, 3 | 4) {
        return Err(Error::Version {
            format: "SIME",
            version: u32::from(version),
        });
    }
    let count = usize::from(reader.short()?);
    let table = Reader(reader.take(count * 16)?, "SIME key table");
    reader.skip(2)?; // Reserved.
    let mut body = Reader(reader.0, "SIME properties");
    body.take(4)?; // Check that the filename offset fits in the header.
    Ok((version, table, Reader(reader.0, "SIME properties")))
}

/// Reads the SIME category map and resolves its 32-bit indices into the original IGT table.
pub fn parse_sime_outfits(data: &[u8]) -> Result<Vec<OutfitCategory>, Error> {
    // Property directory tags encode both the field identity and its stored type.
    const OUTFIT_MAP: u32 = 0xa7a4_9cef;
    const MAP_COUNT: u32 = 0x899c_9a6d;
    const CATEGORY: u32 = 0x50ae_d9e7;
    const INDICES: u32 = 0xb013_af73;
    const CHILD_TAG: u32 = 0xfff7_5a95;

    let (_, mut table, mut body) = sime_header(data)?;
    let keys = (0..table.0.len() / 16)
        .map(|_| table.igt())
        .collect::<Result<Vec<_>, _>>()?;
    let end = body.count()?;
    let properties = Properties::read(body.take(end)?)?;
    let map = Properties::read(properties.value(OUTFIT_MAP)?)?;
    let mut count = Reader(map.value(MAP_COUNT)?, "SIME outfit category count");
    let count = count.word()?;
    if count as usize > map.len() {
        return Err(Error::Invalid("SIME outfit category count"));
    }
    let mut categories = Vec::new();
    for index in 0..count {
        let child = Properties::read(map.value(CHILD_TAG ^ index)?)?;
        let category = Reader(child.value(CATEGORY)?, "SIME outfit category").word()?;
        let mut indices = Reader(child.value(INDICES)?, "SIME outfit indices");
        let count = indices.count()?;
        if count > indices.0.len() / 4 {
            return Err(Error::Truncated("SIME outfit indices"));
        }
        let mut outfits = Vec::new();
        for _ in 0..count {
            let index = indices.count()?;
            let key = keys
                .get(index)
                .copied()
                .flatten()
                .filter(|key| key.type_id == types::SIMO)
                .ok_or(Error::Invalid("SIME outfit key index"))?;
            outfits.push(key);
        }
        categories.push(OutfitCategory { category, outfits });
    }
    Ok(categories)
}

impl From<property_stream::Error> for Error {
    fn from(error: property_stream::Error) -> Self {
        use property_stream::Error as Field;
        match error {
            Field::Header => Self::Truncated("SIME property stream"),
            Field::Version => Self::Invalid("SIME property stream version"),
            Field::Offset => Self::Invalid("SIME property directory offset"),
            Field::Directory => Self::Truncated("SIME property directory"),
            Field::Entry => Self::Invalid("SIME property entry"),
            Field::Missing(_) => Self::Invalid("missing SIME outfit property"),
        }
    }
}

/// Reads version 7 through 21 outfit slots and their declared dependencies.
pub fn parse_simo(data: &[u8]) -> Result<Outfit, Error> {
    read_simo(data, &mut |_| {}).map(|(outfit, _)| outfit)
}

/// Snapshot the live body weights for a model request. The stream layout,
/// including legacy outfits without a fourth weight, stays unchanged.
pub fn copy_simo_with_morph_weights(data: &[u8], weights: [f32; 4]) -> Result<Vec<u8>, Error> {
    OutfitEdits {
        weights: Some(weights),
        ..Default::default()
    }
    .snapshot(data)
}

/// Mutable channels of a loaded SIMO. An explicit zero key clears the map.
#[derive(Clone, Default)]
pub struct OutfitEdits {
    pub weights: Option<[f32; 4]>,
    pub num_curls: Option<f32>,
    pub curl_pixel_radius: Option<f32>,
    pub fur_map: Option<Tgi>,
    /// First matching CASP slot, in the combined text and binary order.
    pub presets: BTreeMap<usize, Arc<[u16]>>,
}

impl OutfitEdits {
    pub fn is_empty(&self) -> bool {
        self.weights.is_none()
            && self.num_curls.is_none()
            && self.curl_pixel_radius.is_none()
            && self.fur_map.is_none()
            && self.presets.is_empty()
    }

    /// Apply the live channels present in this stream version. Older records
    /// retain their layout, including their key index width and legacy tones.
    pub fn snapshot(&self, data: &[u8]) -> Result<Vec<u8>, Error> {
        let mut slots = Vec::new();
        let (parsed, range) = read_simo(data, &mut |range| {
            if !self.presets.is_empty() {
                slots.push(range);
            }
        })?;
        let mut bytes = data.to_vec();
        let appearance = &mut bytes[range];
        if let Some(weights) = self.weights {
            let count = if parsed.version >= 10 { 4 } else { 3 };
            for (field, weight) in appearance.chunks_exact_mut(4).take(count).zip(weights) {
                field.copy_from_slice(&weight.to_le_bytes());
            }
        }
        if parsed.version >= 19 {
            // The optional inline TGI follows the two curl fields at the
            // end of the parsed appearance. It is never a table index.
            let end = appearance.len();
            let end = if parsed.version >= 20 {
                if let Some(key) = self.fur_map {
                    appearance[end - 16..end - 12].copy_from_slice(&key.type_id.to_le_bytes());
                    appearance[end - 12..end - 8].copy_from_slice(&key.group.to_le_bytes());
                    appearance[end - 8..].copy_from_slice(&key.instance.to_le_bytes());
                }
                end - 16
            } else {
                end
            };
            if let Some(value) = self.num_curls {
                appearance[end - 8..end - 4].copy_from_slice(&value.to_le_bytes());
            }
            if let Some(value) = self.curl_pixel_radius {
                appearance[end - 4..end].copy_from_slice(&value.to_le_bytes());
            }
        }
        if !self.presets.is_empty() {
            self.write_presets(&parsed, &slots, &mut bytes)?;
        }
        Ok(bytes)
    }

    fn write_presets(
        &self,
        parsed: &Outfit,
        slots: &[Range<usize>],
        bytes: &mut Vec<u8>,
    ) -> Result<(), Error> {
        let version = parsed.version;
        let count = slots.len();
        let old_size = bytes.len();
        if let Some((&last, _)) = self.presets.last_key_value() {
            if last >= parsed.parts.len() {
                return Err(Error::Invalid("SIMO preset part"));
            }
            // Indexed streams can omit trailing presets. Fill only the gap
            // before a newly assigned one, leaving all existing slots in order.
            if version >= 9 && last >= count {
                let mut extra = Vec::new();
                for index in count..=last {
                    write_xml(
                        &mut extra,
                        version,
                        self.presets
                            .get(&index)
                            .map_or(&[][..], |text| text.as_ref()),
                    )?;
                }
                let start = slots.last().map_or(12, |slot| slot.end);
                bytes.splice(start..start, extra);
                let count = last + 1;
                bytes[8..12].copy_from_slice(&(count as u32).to_le_bytes());
            }
        }
        // Walk backwards so an edit cannot invalidate an earlier byte range.
        for (&index, text) in self.presets.range(..slots.len()).rev() {
            let mut replacement = Vec::new();
            write_xml(&mut replacement, version, text)?;
            bytes.splice(slots[index].clone(), replacement);
        }
        if version >= 8 {
            let body =
                u32::from_le_bytes(bytes[4..8].try_into().expect("validated header")) as usize;
            let tail = old_size - body;
            let updated =
                u32::try_from(bytes.len() - tail).map_err(|_| Error::Invalid("SIMO body size"))?;
            bytes[4..8].copy_from_slice(&updated.to_le_bytes());
        }
        Ok(())
    }
}

fn write_xml(bytes: &mut Vec<u8>, version: u32, units: &[u16]) -> Result<(), Error> {
    let len = u32::try_from(units.len()).map_err(|_| Error::Invalid("SIMO XML length"))?;
    if version >= 15 {
        bytes.push(0);
    }
    bytes.extend(len.to_le_bytes());
    bytes.extend(units.iter().flat_map(|unit| unit.to_le_bytes()));
    Ok(())
}

fn read_simo(
    data: &[u8],
    slot: &mut impl FnMut(Range<usize>),
) -> Result<(Outfit, Range<usize>), Error> {
    let mut reader = Reader(data, "SIMO header");
    let version = reader.word()?;
    match version {
        7 => Ok((parse_inline_outfit(reader, slot)?, 4..16)),
        8..=21 => parse_indexed_outfit(reader, version, slot),
        _ => Err(Error::Version {
            format: "SIMO",
            version,
        }),
    }
}

fn parse_inline_outfit(
    mut body: Reader<'_>,
    slot: &mut impl FnMut(Range<usize>),
) -> Result<Outfit, Error> {
    let end = body.0.len() + 4;
    let body_weights = read_body_weights(&mut body)?;
    let age = body.word()?;
    let gender = body.word()?;
    let species = body.word()?;
    let skin_tone = body.igt()?;
    let hair_tone = body.igt()?;
    let mut dependencies = Vec::new();
    dependencies.extend(skin_tone);
    dependencies.extend(hair_tone);
    let skin_tone_position = body.float("SIMO skin tone position")?;
    body.skip(4)?; // Legacy hair tone position.
    let mut parts = Vec::new();
    let mut xml = Vec::new();
    for _ in 0..body.byte()? {
        let key = body.tgi()?;
        dependencies.extend(key);
        let mut material_pairs = Vec::new();
        for _ in 0..body.byte()? {
            let pair = [body.tgi()?, body.tgi()?];
            dependencies.extend(pair.into_iter().flatten());
            material_pairs.push(pair);
        }
        let start = end - body.0.len();
        xml.push(read_xml_preset(&mut body, parts.len())?);
        slot(start..end - body.0.len());
        parts.push(OutfitPart {
            key,
            category: None,
            material_pairs,
        });
    }
    let face_blends = read_blends(&mut body, 7, &[])?;
    dependencies.extend(face_blends.iter().filter_map(|blend| blend.key));
    if !body.0.is_empty() {
        return Err(Error::Invalid("SIMO v7 record length"));
    }
    Ok(Outfit {
        version: 7,
        uniform_components: u64::MAX,
        appearance: Appearance {
            age,
            gender,
            species: Some(species),
            body_weights: Some(body_weights),
            morph_d: None,
            skin_tone,
            skin_tone_position: Some(skin_tone_position),
            hair_tone,
            hair_colors: None,
            muscle: None,
            breast: None,
            num_curls: None,
            curl_pixel_radius: None,
            fur_map: None,
        },
        parts,
        face_blends,
        xml,
        binary_presets: Vec::new(),
        preset_keys: Vec::new(),
        dependencies,
    })
}

fn parse_indexed_outfit(
    mut reader: Reader<'_>,
    version: u32,
    slot: &mut impl FnMut(Range<usize>),
) -> Result<(Outfit, Range<usize>), Error> {
    let offset = reader.count()?;
    let (body, table) = reader
        .0
        .split_at_checked(offset)
        .ok_or(Error::Truncated("SIMO key table offset"))?;
    let mut table = Reader(table, "SIMO key table");
    let wide = version >= 21;
    let count = table.index(wide)?;
    if table.0.len() != count * 16 {
        return Err(Error::Invalid("SIMO key table size"));
    }
    let keys = (0..count)
        .map(|_| table.igt())
        .collect::<Result<Vec<_>, _>>()?;
    let mut dependencies: Vec<_> = keys.iter().copied().flatten().collect();
    let mut body = Reader(body, "SIMO body");
    let (mut xml, binary_presets) = read_outfit_prefix(&mut body, version, slot)?;
    let uniform_components = if version >= 14 {
        let mask = u64::from_le_bytes(body.array()?);
        if version < 19 && mask != u64::MAX {
            // The old high flags were moved up twelve positions.
            (mask & 0x0000_ffff_ffff_ffff) | ((mask & 0xffff_0000_0000_0000) << 12)
        } else {
            mask
        }
    } else {
        u64::MAX
    };
    // The table offset counts from the end of the two-word header.
    let weight_offset = 8 + (offset - body.0.len());
    let appearance = read_appearance(&mut body, version, &keys)?;
    let appearance_end = 8 + (offset - body.0.len());
    dependencies.extend(appearance.fur_map);

    let mut parts = Vec::new();
    for _ in 0..body.byte()? {
        let key = indexed(&mut body, &keys, wide, "CAS part")?;
        let category = (version >= 13).then(|| body.word()).transpose()?;
        let mut material_pairs = Vec::new();
        for _ in 0..body.byte()? {
            material_pairs.push([
                indexed(&mut body, &keys, wide, "material")?,
                indexed(&mut body, &keys, wide, "material")?,
            ]);
        }
        if version == 8 {
            let start = 8 + offset - body.0.len();
            xml.push(read_xml_preset(&mut body, parts.len())?);
            slot(start..8 + offset - body.0.len());
        }
        parts.push(OutfitPart {
            key,
            category,
            material_pairs,
        });
    }
    let face_blends = read_blends(&mut body, version, &keys)?;
    if !body.0.is_empty() {
        return Err(Error::Invalid("SIMO body length"));
    }
    let outfit = Outfit {
        version,
        uniform_components,
        appearance,
        parts,
        face_blends,
        xml,
        preset_keys: if binary_presets.is_empty() {
            Vec::new()
        } else {
            keys
        },
        binary_presets,
        dependencies,
    };
    Ok((outfit, weight_offset..appearance_end))
}

fn read_blends(
    body: &mut Reader<'_>,
    version: u32,
    keys: &[Option<Tgi>],
) -> Result<Vec<FaceBlend>, Error> {
    if body.byte()? != 0 {
        return Err(Error::Invalid("SIMO separator"));
    }
    let mut face_blends = Vec::new();
    for _ in 0..body.byte()? {
        let key = if version == 7 {
            body.tgi()?
        } else {
            indexed(body, keys, version >= 21, "face part")?
        };
        if version < 16 {
            body.skip(4)?; // Obsolete per-blend field.
        }
        face_blends.push(FaceBlend {
            key,
            weight: body.float("SIMO face weight")?,
        });
    }
    Ok(face_blends)
}

fn read_xml_preset(body: &mut Reader<'_>, part_index: usize) -> Result<OutfitXml, Error> {
    let len = body
        .count()?
        .checked_mul(2)
        .ok_or(Error::Invalid("SIMO XML preset length"))?;
    Ok(OutfitXml {
        part_index,
        marker: 0,
        xml_utf16le: body.take(len)?.to_vec(),
    })
}

fn read_outfit_prefix(
    body: &mut Reader<'_>,
    version: u32,
    slot: &mut impl FnMut(Range<usize>),
) -> Result<(Vec<OutfitXml>, Vec<BinaryPreset>), Error> {
    let end = body.0.len() + 8;
    let mut presets = Vec::new();
    let mut binary = Vec::new();
    if version >= 9 {
        for part_index in 0..body.count()? {
            let start = end - body.0.len();
            let marker = if version >= 15 { body.byte()? } else { 0 };
            if marker != 0 {
                binary.push(read_binary_preset(body, marker, part_index)?);
            } else {
                presets.push(read_xml_preset(body, part_index)?);
            }
            slot(start..end - body.0.len());
        }
    }
    Ok((presets, binary))
}

/// A u16 marker 0x42, a u32 block size, the block, then a u32 count of 16-byte keys.
fn read_binary_preset(
    body: &mut Reader<'_>,
    marker: u8,
    part_index: usize,
) -> Result<BinaryPreset, Error> {
    if body.short()? != BINARY_PRESET {
        return Err(Error::Invalid("SIMO binary preset marker"));
    }
    let size = body.count()?;
    let data = body.take(size)?.to_vec();
    let count = body.count()?;
    let mut key_records = Vec::new();
    for _ in 0..count {
        key_records.push(body.array()?);
    }
    Ok(BinaryPreset {
        part_index,
        marker,
        data,
        key_records,
    })
}

fn read_body_weights(body: &mut Reader<'_>) -> Result<[f32; 3], Error> {
    Ok([
        body.float("SIMO body weight")?,
        body.float("SIMO fitness")?,
        body.float("SIMO body weight")?,
    ])
}

fn read_appearance(
    body: &mut Reader<'_>,
    version: u32,
    keys: &[Option<Tgi>],
) -> Result<Appearance, Error> {
    let body_weights = read_body_weights(body)?;
    let morph_d = (version >= 10)
        .then(|| body.word().map(f32::from_bits))
        .transpose()?;
    let age = body.word()?;
    let gender = body.word()?;
    let species = body.word()?;
    if version >= 13 {
        body.skip(4)?;
    }
    let skin_tone = indexed(body, keys, version >= 21, "skin tone")?;
    let hair_tone = (version <= 10)
        .then(|| indexed(body, keys, false, "hair tone"))
        .transpose()?
        .flatten();
    let skin_tone_position = body.float("SIMO skin tone position")?;
    let mut appearance = Appearance {
        age,
        gender,
        species: Some(species),
        body_weights: Some(body_weights),
        morph_d,
        skin_tone,
        skin_tone_position: Some(skin_tone_position),
        hair_tone,
        hair_colors: None,
        muscle: None,
        breast: None,
        num_curls: None,
        curl_pixel_radius: None,
        fur_map: None,
    };
    if version <= 10 {
        body.skip(4)?; // Legacy hair tone position.
    }
    if version >= 17 {
        appearance.muscle = Some(body.float("SIMO muscle weight")?);
    }
    if version >= 18 {
        appearance.breast = Some(body.float("SIMO breast weight")?);
    }
    if version >= 12 {
        appearance.hair_colors = Some([body.word()?, body.word()?, body.word()?]);
    }
    if version >= 19 {
        appearance.num_curls = Some(f32::from_bits(body.word()?));
        appearance.curl_pixel_radius = Some(f32::from_bits(body.word()?));
    }
    if version >= 20 {
        appearance.fur_map = body.tgi()?;
    }
    Ok(appearance)
}

fn indexed(
    body: &mut Reader<'_>,
    keys: &[Option<Tgi>],
    wide: bool,
    field: &'static str,
) -> Result<Option<Tgi>, Error> {
    let index = body.index(wide)?;
    let empty = if wide {
        usize::from(u16::MAX)
    } else {
        usize::from(u8::MAX)
    };
    if index == empty {
        return Ok(None);
    }
    keys.get(index).copied().ok_or(Error::KeyIndex {
        field,
        index,
        count: keys.len(),
    })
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
    fn skip(&mut self, count: usize) -> Result<(), Error> {
        self.take(count).map(|_| ())
    }
    fn byte(&mut self) -> Result<u8, Error> {
        Ok(self.array::<1>()?[0])
    }
    fn short(&mut self) -> Result<u16, Error> {
        Ok(u16::from_le_bytes(self.array()?))
    }
    fn word(&mut self) -> Result<u32, Error> {
        Ok(u32::from_le_bytes(self.array()?))
    }
    fn float(&mut self, field: &'static str) -> Result<f32, Error> {
        let float = f32::from_bits(self.word()?);
        if float.is_finite() {
            Ok(float)
        } else {
            Err(Error::Invalid(field))
        }
    }
    fn count(&mut self) -> Result<usize, Error> {
        Ok(self.word()? as usize)
    }
    fn index(&mut self, wide: bool) -> Result<usize, Error> {
        if wide {
            Ok(usize::from(self.short()?))
        } else {
            Ok(usize::from(self.byte()?))
        }
    }
    fn igt(&mut self) -> Result<Option<Tgi>, Error> {
        let instance = u64::from_le_bytes(self.array()?);
        let group = self.word()?;
        let type_id = self.word()?;
        Ok((type_id != 0).then_some(Tgi {
            type_id,
            group,
            instance,
        }))
    }
    fn tgi(&mut self) -> Result<Option<Tgi>, Error> {
        let type_id = self.word()?;
        let group = self.word()?;
        let instance = u64::from_le_bytes(self.array()?);
        Ok((type_id != 0).then_some(Tgi {
            type_id,
            group,
            instance,
        }))
    }
}
