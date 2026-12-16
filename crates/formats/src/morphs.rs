use oh_dbpf::Tgi;

use crate::{
    rcol::{self, reader::Reader},
    types,
};

/// A structural error or an unconfirmed morph format version.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("unsupported {kind} version {version:#x}")]
    Version { kind: &'static str, version: u32 },
    #[error("invalid {0}")]
    Invalid(&'static str),
    #[error("empty morph placeholder")]
    Placeholder,
    #[error(transparent)]
    Input(#[from] rcol::Error),
}

/// One BOND adjustment addressed by the rig's stored bone hash.
#[derive(Debug, PartialEq)]
pub struct BoneDelta {
    pub hash: u32,
    pub translation: [f32; 3],
    pub scale: [f32; 3],
    /// Offsets to the local bind quaternion in XYZW order.
    pub rotation: [f32; 4],
}

/// Decodes the untagged version-one BOND block from its RCOL container.
pub fn parse_bone_deltas(data: &[u8]) -> Result<Vec<BoneDelta>, Error> {
    let container = rcol::parse(data)?;
    let mut blocks = container
        .chunks
        .iter()
        .filter(|block| block.tgi.type_id == types::BONE_DELTA);
    let block = blocks.next().ok_or(Error::Invalid("BOND chunk"))?;
    if blocks.next().is_some() {
        return Err(Error::Invalid("multiple BOND chunks"));
    }
    let mut reader = Reader::new(block.data, "BOND chunk");
    let version = reader.word()?;
    if version != 1 {
        return Err(Error::Version {
            kind: "BOND",
            version,
        });
    }
    let count = reader.count()?;
    if count.checked_mul(44) != Some(reader.remaining().len()) {
        return Err(Error::Invalid("BOND adjustment table size"));
    }
    (0..count)
        .map(|_| {
            Ok(BoneDelta {
                hash: reader.word()?,
                translation: bone_components(&mut reader)?,
                scale: bone_components(&mut reader)?,
                rotation: bone_components(&mut reader)?,
            })
        })
        .collect()
}

fn bone_components<const N: usize>(reader: &mut Reader<'_>) -> Result<[f32; N], Error> {
    let mut values = [0.; N];
    for value in &mut values {
        *value = f32::from_bits(reader.word()?);
        if !value.is_finite() {
            return Err(Error::Invalid("nonfinite BOND component"));
        }
    }
    Ok(values)
}

/// Optional position and normal contributions for one source vertex ID.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Delta {
    pub position: Option<[f32; 3]>,
    pub normal: Option<[f32; 3]>,
}

/// One level with an ID interval and a sparse set of active deltas.
#[derive(Debug)]
pub struct Level {
    pub first_vertex: u32,
    pub vertex_count: u32,
    deltas: Vec<(u32, Delta)>,
}

impl Level {
    /// Whether the level has any position or normal contributions.
    pub fn has_deltas(&self) -> bool {
        !self.deltas.is_empty()
    }

    /// Whether a source ID belongs to this level, including vertices without a delta.
    pub fn contains(&self, id: u32) -> bool {
        id.checked_sub(self.first_vertex)
            .is_some_and(|offset| offset < self.vertex_count)
    }

    /// Returns the contribution for an individual vertex, if present.
    pub fn delta(&self, id: u32) -> Option<Delta> {
        let index = self.deltas.binary_search_by_key(&id, |&(id, _)| id).ok()?;
        Some(self.deltas[index].1)
    }
}

/// Region and applicability flags together with the four ordered BGEO levels.
#[derive(Debug)]
pub struct GeometryRegion {
    pub applicability: u32,
    pub region: u32,
    pub levels: [Level; 4],
}

/// Validated blend geometry.
#[derive(Debug)]
pub struct Geometry {
    pub regions: Vec<GeometryRegion>,
}

/// Parses the confirmed PC BGEO layout and resolves each packed vector reference.
pub fn parse_geometry(data: &[u8]) -> Result<Geometry, Error> {
    if data == [0] {
        return Err(Error::Placeholder);
    }
    let mut header = Reader::tagged(data, b"BGEO", "BGEO tag")?;
    version(&mut header, "BGEO", 0x300)?;
    let region_count = header.count()?;
    let level_count = header.count()?;
    let flag_count = header.count()?;
    let vector_count = header.count()?;
    let region_header_size = header.count()?;
    let level_size = header.count()?;
    let region_start = header.count()?;
    let flag_start = header.count()?;
    let vector_start = header.count()?;
    if (level_count, region_header_size, level_size) != (4, 8, 12)
        || region_start != 44
        || section_end(region_start, region_count, 56) != Some(flag_start)
        || section_end(flag_start, flag_count, 2) != Some(vector_start)
        || section_end(vector_start, vector_count, 6) != Some(data.len())
    {
        return Err(Error::Invalid("BGEO section bounds"));
    }
    let mut regions = Reader::new(&data[region_start..flag_start], "BGEO region");
    let mut pointers = Reader::new(&data[flag_start..vector_start], "BGEO vertex map");
    let vectors = &data[vector_start..];
    let mut cursor = 0i64;
    let mut vector_total = 0usize;
    let mut result = Vec::new();
    for _ in 0..region_count {
        let applicability = regions.word()?;
        let region = regions.word()?;
        let mut levels = Vec::with_capacity(4);
        for _ in 0..4 {
            let first_vertex = regions.word()?;
            let vertex_count = regions.word()?;
            let level_vectors = regions.count()?;
            let vector_base = vector_total as i64;
            vector_total = vector_total
                .checked_add(level_vectors)
                .filter(|&count| count <= vector_count)
                .ok_or(Error::Invalid("BGEO level vector count"))?;
            let flags = pointers.take(
                (vertex_count as usize)
                    .checked_mul(2)
                    .ok_or(Error::Invalid("BGEO vertex count"))?,
            )?;
            if vertex_count > 0 && first_vertex.checked_add(vertex_count - 1).is_none() {
                return Err(Error::Invalid("BGEO vertex ID range"));
            }
            let mut deltas = Vec::new();
            for (index, word) in flags.chunks_exact(2).enumerate() {
                let word = i16::from_le_bytes([word[0], word[1]]);
                cursor += i64::from(word >> 2);
                let vector_index = vector_base + cursor;
                let position = if word & 1 != 0 {
                    Some(vector(vectors, vector_index)?)
                } else {
                    None
                };
                let normal = if word & 2 != 0 {
                    Some(vector(
                        vectors,
                        vector_index + i64::from(position.is_some()),
                    )?)
                } else {
                    None
                };
                if position.is_some() || normal.is_some() {
                    deltas.push((first_vertex + index as u32, Delta { position, normal }));
                }
            }
            levels.push(Level {
                first_vertex,
                vertex_count,
                deltas,
            });
        }
        result.push(GeometryRegion {
            applicability,
            region,
            levels: levels
                .try_into()
                .map_err(|_| Error::Invalid("BGEO level count"))?,
        });
    }
    if !pointers.remaining().is_empty() || vector_total != vector_count {
        return Err(Error::Invalid("BGEO totals"));
    }
    Ok(Geometry { regions: result })
}

fn section_end(start: usize, count: usize, stride: usize) -> Option<usize> {
    start.checked_add(count.checked_mul(stride)?)
}

fn vector(data: &[u8], index: i64) -> Result<[f32; 3], Error> {
    let start = usize::try_from(index)
        .ok()
        .and_then(|index| index.checked_mul(6))
        .ok_or(Error::Invalid("BGEO delta index"))?;
    let bytes = data
        .get(start..)
        .and_then(<[u8]>::first_chunk::<6>)
        .ok_or(Error::Invalid("BGEO delta index"))?;
    Ok([0, 2, 4].map(|i| {
        let raw = u16::from_le_bytes([bytes[i], bytes[i + 1]]);
        f32::from((raw ^ 0x8000) as i16) / 2000.0
    }))
}

/// One geometry or skeletal blend reference.
#[derive(Debug)]
pub struct Reference {
    pub applicability: u32,
    pub amount: f32,
    pub target: Option<Tgi>,
}

/// Contributions grouped by the declared body or face region.
#[derive(Debug)]
pub struct BlendRegion {
    pub region: u32,
    pub geometry: Vec<Reference>,
    pub bones: Vec<Reference>,
}

/// A facial, body, expression or fur blend with region-specific references.
#[derive(Debug)]
pub struct Blend {
    /// Original UTF-16 code units, without an implicit terminator.
    pub name: Vec<u16>,
    pub blend_type: u32,
    pub geometry: Option<Tgi>,
    pub regions: Vec<BlendRegion>,
}

/// Versions 3–6 store each TGI inline. Version 7 indexes the keys, and
/// version 8 adds a direct geometry key before the regions.
pub fn parse_blend(data: &[u8]) -> Result<Blend, Error> {
    if data == [0] {
        return Err(Error::Placeholder);
    }
    let kind = "FACE/BBLN";
    let mut header = Reader::new(data, kind);
    let version = header.word()?;
    let (mut body, keys) = match version {
        3..=6 => (header, None),
        7 | 8 => {
            let bias = if version == 8 { 8 } else { 0 };
            let (body, keys) = keyed(header, kind, bias)?;
            (body, Some(keys))
        }
        _ => return Err(Error::Version { kind, version }),
    };
    let name_length = string_length(&mut body)?;
    if name_length % 2 != 0 {
        return Err(Error::Invalid("blend name byte count"));
    }
    let name = body
        .take(name_length)?
        .chunks_exact(2)
        .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
        .collect();
    let blend_type = body.word()?;
    let geometry = if version == 8 {
        let direct = read_tgi(&mut body)?;
        (direct.type_id != 0).then_some(direct)
    } else {
        None
    };
    let mut regions = Vec::new();
    for _ in 0..body.count()? {
        regions.push(BlendRegion {
            region: body.word()?,
            geometry: read_references(&mut body, keys.as_deref())?,
            bones: read_references(&mut body, keys.as_deref())?,
        });
    }
    end(&body)?;
    Ok(Blend {
        name,
        blend_type,
        geometry,
        regions,
    })
}

/// One slider references either one or two ordered facial blend resources.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlendUnit {
    pub localization: u64,
    pub keys: Vec<Tgi>,
    pub bidirectional: bool,
    pub region: u32,
    pub category: u32,
    pub sort_index: i32,
}

/// Versions one and two place the localization key after the key indices.
pub fn parse_blend_unit(data: &[u8]) -> Result<BlendUnit, Error> {
    let mut header = Reader::new(data, "FBLN");
    let version = header.word()?;
    if !(1..=3).contains(&version) {
        return Err(Error::Version {
            kind: "FBLN",
            version,
        });
    }
    let (mut body, table) = keyed(header, "FBLN", 0)?;
    let mut localization = if version == 3 {
        u64::from_le_bytes(body.array()?)
    } else {
        0
    };
    let count = body.count()?;
    if !(1..=2).contains(&count) {
        return Err(Error::Invalid("blend unit key count"));
    }
    let mut keys = Vec::with_capacity(count);
    for _ in 0..count {
        let index = body.word()? as usize;
        keys.push(
            *table
                .get(index)
                .ok_or(Error::Invalid("blend unit key index"))?,
        );
    }
    if version < 3 {
        localization = u64::from_le_bytes(body.array()?);
    }
    let [direction] = body.array::<1>()?;
    let region = body.word()?;
    let category = body.word()?;
    let sort_index = if version >= 2 { body.word()? as i32 } else { 0 };
    end(&body)?;
    Ok(BlendUnit {
        localization,
        keys,
        bidirectional: direction != 0,
        region,
        category,
        sort_index,
    })
}

/// Ordered keys for consumers that only need the references.
pub fn parse_unit(data: &[u8]) -> Result<Vec<Option<Tgi>>, Error> {
    Ok(parse_blend_unit(data)?
        .keys
        .into_iter()
        .map(|key| (key.type_id != 0).then_some(key))
        .collect())
}

fn keyed<'a>(
    mut header: Reader<'a>,
    kind: &'static str,
    size_bias: usize,
) -> Result<(Reader<'a>, Vec<Tgi>), Error> {
    let offset = header.count()?;
    let size = header.count()?;
    let body_size = offset
        .checked_sub(4)
        .ok_or(Error::Invalid("blend key table offset"))?;
    let body = Reader::new(header.take(body_size)?, kind);
    if header.remaining().len().checked_add(size_bias) != Some(size) {
        return Err(Error::Invalid("blend key table size"));
    }
    let count = header.count()?;
    if count.checked_mul(16) != Some(header.remaining().len()) {
        return Err(Error::Invalid("blend key count"));
    }
    let keys = (0..count)
        .map(|_| read_tgi(&mut header))
        .collect::<Result<Vec<_>, _>>()?;
    Ok((body, keys))
}

fn version(reader: &mut Reader<'_>, kind: &'static str, expected: u32) -> Result<(), Error> {
    let version = reader.word()?;
    if version != expected {
        return Err(Error::Version { kind, version });
    }
    Ok(())
}

fn read_tgi(reader: &mut Reader<'_>) -> Result<Tgi, Error> {
    Ok(Tgi {
        type_id: reader.word()?,
        group: reader.word()?,
        instance: u64::from_le_bytes(reader.array()?),
    })
}

fn string_length(reader: &mut Reader<'_>) -> Result<usize, Error> {
    let mut length = 0;
    for shift in (0..=28).step_by(7) {
        let [byte] = reader.array::<1>()?;
        if shift == 28 && byte >= 16 {
            break;
        }
        length |= usize::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(length);
        }
    }
    Err(Error::Invalid("blend name length"))
}

fn read_references(reader: &mut Reader<'_>, keys: Option<&[Tgi]>) -> Result<Vec<Reference>, Error> {
    let mut references = Vec::new();
    for _ in 0..reader.count()? {
        let applicability = reader.word()?;
        let amount = f32::from_bits(reader.word()?);
        if !amount.is_finite() {
            return Err(Error::Invalid("blend reference weight"));
        }
        references.push(Reference {
            applicability,
            amount,
            target: match keys {
                Some(keys) => lookup(keys, reader.word()?)?,
                None => {
                    let key = read_tgi(reader)?;
                    (key.type_id != 0).then_some(key)
                }
            },
        });
    }
    Ok(references)
}

fn lookup(keys: &[Tgi], index: u32) -> Result<Option<Tgi>, Error> {
    if index == u32::MAX || (index == 0 && keys.is_empty()) {
        return Ok(None);
    }
    let key = *keys
        .get(index as usize)
        .ok_or(Error::Invalid("blend key index"))?;
    Ok((key.type_id != 0).then_some(key))
}

fn end(reader: &Reader<'_>) -> Result<(), Error> {
    if !reader.remaining().is_empty() {
        return Err(Error::Invalid("blend body size"));
    }
    Ok(())
}
