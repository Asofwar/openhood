//! Catalog wall products (`9151E6BC`) as TS3W reads them.
//!
//! See `docs/formats/catalog-wall.md`.

use thiserror::Error;

/// Resource type of catalog walls.
pub const TYPE: u32 = 0x9151_E6BC;

/// Instance of the `Pool` wall, the FNV-1 64 hash of `pool`.
pub const POOL: u64 = 0xACCB_E77E_B1D1_8D97;
/// Instance of the `Normal` wall, which is built unless another one is named.
pub const NORMAL: u64 = 0xB76D_4997_A19D_6098;
/// Instance of the `Fountain` wall.
pub const FOUNTAIN: u64 = 0xE2E6_DC49_C73E_D2D5;
/// Instance of the `Deck` wall.
pub const DECK: u64 = 0x14ED_BF7E_ECDA_C3D6;
/// Instance of the `Foundation` wall.
pub const FOUNDATION: u64 = 0x41B3_4ACD_2EBE_B4CE;
/// Instance of the `Basement` wall.
pub const BASEMENT: u64 = 0xF643_B061_70A0_64A6;
/// Instance of the `Platform` wall.
pub const PLATFORM: u64 = 0x2A6F_465F_137C_E4C0;

/// The fields of a catalog wall up to the build product block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogWall {
    /// Wall record version.
    pub version: u32,
    /// Product name key or text (`+0x38`).
    pub name: String,
    /// Build product `+0x88`: wall type.
    pub kind: u32,
    /// Build product `+0x8C`.
    pub field_8c: u32,
    /// Build product `+0x90` flags; versions below 2 add `0xE000`.
    pub flags: u32,
    /// Build product `+0x94`.
    pub shape: u32,
    /// Build product `+0x98`..`+0xA4`.
    pub tail: [u32; 4],
}

/// Failure to read a catalog wall.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum Error {
    /// The record ends early.
    #[error("truncated catalog wall")]
    Truncated,
    /// A version 2 record has no reference table.
    #[error("catalog wall without a reference table")]
    NoReferences,
    /// A string is not valid UTF-16.
    #[error("invalid catalog wall string")]
    Text,
    #[error("unsupported catalog finish version {0}")]
    FinishVersion(u32),
    #[error("unexpected catalog finish length")]
    FinishLength,
    #[error("unsupported terrain paint brush version {0}")]
    BrushVersion(u32),
    #[error("unexpected terrain paint brush length")]
    BrushLength,
}

struct Reader<'a> {
    bytes: &'a [u8],
}

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        let (head, tail) = self
            .bytes
            .split_first_chunk::<N>()
            .ok_or(Error::Truncated)?;
        self.bytes = tail;
        Ok(*head)
    }

    fn u8(&mut self) -> Result<u8, Error> {
        Ok(self.take::<1>()?[0])
    }

    fn u32(&mut self) -> Result<u32, Error> {
        Ok(u32::from_le_bytes(self.take()?))
    }

    fn skip(&mut self, n: usize) -> Result<(), Error> {
        self.bytes = self.bytes.get(n..).ok_or(Error::Truncated)?;
        Ok(())
    }

    /// Catalog text uses a 7-bit byte length followed by big-endian UTF-16 units.
    fn text(&mut self) -> Result<String, Error> {
        let mut length = 0u32;
        let mut shift = 0u32;
        loop {
            let byte = self.u8()?;
            length = length.wrapping_add(u32::from(byte & 0x7F).wrapping_shl(shift));
            shift += 7;
            if byte & 0x80 == 0 {
                break;
            }
        }
        let units = (length >> 1) as usize;
        let bytes = self.bytes.get(..units * 2).ok_or(Error::Truncated)?;
        self.bytes = &self.bytes[units * 2..];
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16(&units).map_err(|_| Error::Text)
    }
}

/// Reads the wall version and, from version 2, the reference table header.
/// The build product follows with its common product block.
pub fn parse(bytes: &[u8]) -> Result<CatalogWall, Error> {
    Ok(structural(bytes)?.0)
}

fn structural(bytes: &[u8]) -> Result<(CatalogWall, Reader<'_>), Error> {
    let mut r = Reader { bytes };
    let version = r.u32()?;
    if version >= 2 && r.u32()? == 0 {
        return Err(Error::NoReferences);
    }
    if version >= 2 {
        r.u32()?;
    }
    let build = r.u32()?;
    let name = common_product(&mut r)?;
    let kind = r.u32()?;
    let field_8c = r.u32()?;
    let mut flags = r.u32()?;
    if build < 2 {
        flags |= 0xE000;
    }
    let shape = r.u32()?;
    let tail = [r.u32()?, r.u32()?, r.u32()?, r.u32()?];
    Ok((
        CatalogWall {
            version,
            name,
            kind,
            field_8c,
            flags,
            shape,
            tail,
        },
        r,
    ))
}

/// Get the original wall finish. Product data may have further fields
/// before the reference table, so use the header offset to locate it.
pub fn default_finish(bytes: &[u8]) -> Result<Option<oh_dbpf::Tgi>, Error> {
    let (wall, mut body) = structural(bytes)?;
    let mut record = if wall.version >= 2 {
        let index = body.u32()?;
        if index == u32::MAX {
            return Ok(None);
        }
        let mut header = Reader { bytes: &bytes[4..] };
        let offset = (header.u32()? as usize)
            .checked_add(8)
            .ok_or(Error::Truncated)?;
        let size = header.u32()? as usize;
        let mut table = Reader {
            bytes: bytes
                .get(offset..)
                .and_then(|b| b.get(..size))
                .ok_or(Error::Truncated)?,
        };
        let count = table.u32()?;
        if index >= count || (count as usize).checked_mul(16) != Some(table.bytes.len()) {
            return Err(Error::NoReferences);
        }
        table.skip(index as usize * 16)?;
        table
    } else {
        body
    };
    Ok(Some(oh_dbpf::Tgi {
        type_id: record.u32()?,
        group: record.u32()?,
        instance: u64::from_le_bytes(record.take()?),
    }))
}

fn common_product(r: &mut Reader<'_>) -> Result<String, Error> {
    let p = r.u32()?;
    if p >= 10 {
        r.skip(16)?;
    }
    let name = r.text()?;
    r.text()?;
    r.skip(13)?;
    if p < 6 {
        r.text()?;
    }
    r.skip(if p < 9 { 16 } else { 8 })?;
    r.u8()?;
    for (from, size) in [(3, 4), (7, 4), (8, 1), (11, 1), (12, 4)] {
        if p >= from {
            r.skip(size)?;
        }
    }
    if (4..=9).contains(&p) {
        r.skip(16)?;
    }
    for (from, size) in [(13, 1), (14, 1), (15, 4)] {
        if p >= from {
            r.skip(size)?;
        }
    }
    Ok(name)
}

/// Catalog terrain paint brushes associate a diffuse texture with a surface.
pub const TERRAIN_BRUSH_TYPE: u32 = 0x04ED_4BB2;

/// Read the painted texture (distinct from the brush tip) and its material
/// index. Older products without an index do not override the ground.
pub fn parse_terrain_brush(bytes: &[u8]) -> Result<(oh_dbpf::Tgi, u32), Error> {
    let mut r = Reader { bytes };
    let version = r.u32()?;
    if !(1..=4).contains(&version) {
        return Err(Error::BrushVersion(version));
    }
    r.u32()?; // Brush version
    common_product(&mut r)?;
    // Two controls, the tip key, three scalars, a flag and a final word.
    r.skip(8 + 16 + 12 + 1 + 4)?;
    let texture = oh_dbpf::Tgi {
        type_id: r.u32()?,
        group: r.u32()?,
        instance: u64::from_le_bytes(r.take()?),
    };
    let surface = if version >= 3 { r.u32()? } else { 0 };
    if version >= 4 {
        r.u32()?;
    }
    if !r.bytes.is_empty() {
        return Err(Error::BrushLength);
    }
    Ok((texture, surface))
}

/// Wall and floor finish product, separate from the structural wall.
pub const FINISH_TYPE: u32 = 0x515C_A4CD;

/// Material selection fields of an installed finish product.
#[derive(Debug, PartialEq, Eq)]
pub struct Finish {
    pub kind: u32,
    pub category: u32,
    pub material: String,
    pub surface: u32,
}

/// Read the material after the inline presets and common catalog data.
pub fn parse_finish(bytes: &[u8]) -> Result<Finish, Error> {
    let mut r = Reader { bytes };
    let version = r.u32()?;
    if !(12..=13).contains(&version) {
        return Err(Error::FinishVersion(version));
    }
    let offset = (r.u32()? as usize).checked_add(8).ok_or(Error::Truncated)?;
    let length = r.u32()? as usize;
    let mut table = Reader {
        bytes: bytes
            .get(offset..)
            .and_then(|s| s.get(..length))
            .ok_or(Error::Truncated)?,
    };
    let entries = table.u32()?;
    if (entries as usize).checked_mul(16) != Some(table.bytes.len()) {
        return Err(Error::NoReferences);
    }
    r.bytes = bytes.get(12..offset).ok_or(Error::Truncated)?;
    for _ in 0..r.u32()? {
        let unit = if r.u8()? == 0 { 2 } else { 1 };
        let size = (r.u32()? as usize)
            .checked_mul(unit)
            .ok_or(Error::Truncated)?;
        r.skip(size)?;
        r.skip(16)?;
    }
    common_product(&mut r)?;
    let kind = r.u32()?;
    if r.u32()? >= entries {
        return Err(Error::NoReferences);
    }
    let category = r.u32()?;
    let material = r.text()?;
    let surface = r.u32()?;
    r.u32()?;
    if !r.bytes.is_empty() {
        return Err(Error::FinishLength);
    }
    Ok(Finish {
        kind,
        category,
        material,
        surface: if version >= 13 { surface } else { 0 },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Vec<u8> {
        let units: Vec<u8> = s.encode_utf16().flat_map(u16::to_be_bytes).collect();
        let mut out = vec![units.len() as u8];
        out.extend(units);
        out
    }

    fn wall(build: u32, product: u32) -> Vec<u8> {
        let mut b = Vec::new();
        for v in [2u32, 190, 20, build, product] {
            b.extend(v.to_le_bytes());
        }
        if product >= 10 {
            b.extend([0u8; 16]);
        }
        b.extend(text("Normal"));
        b.extend(text("Normal wall."));
        b.extend([0u8; 13]);
        if product < 6 {
            b.extend(text("old"));
        }
        b.extend(vec![0u8; if product < 9 { 16 } else { 8 }]);
        b.push(0);
        for (from, size) in [(3, 4), (7, 4), (8, 1), (11, 1), (12, 4)] {
            if product >= from {
                b.extend(vec![0u8; size]);
            }
        }
        if (4..=9).contains(&product) {
            b.extend([0u8; 16]);
        }
        for (from, size) in [(13, 1), (14, 1), (15, 4)] {
            if product >= from {
                b.extend(vec![0u8; size]);
            }
        }
        for v in [10u32, 0, 0x1FDCF, 5, 7, 4, 1, 0x11] {
            b.extend(v.to_le_bytes());
        }
        b
    }

    #[test]
    fn default_finish_selects_the_referenced_entry_and_checks_the_table() {
        let mut bytes = wall(2, 12);
        bytes.extend(1u32.to_le_bytes());
        bytes.extend(0u32.to_le_bytes());
        let offset = bytes.len() as u32 - 8;
        bytes[4..8].copy_from_slice(&offset.to_le_bytes());
        bytes[8..12].copy_from_slice(&36u32.to_le_bytes());
        bytes.extend(2u32.to_le_bytes());
        bytes.extend([0; 16]);
        bytes.extend(FINISH_TYPE.to_le_bytes());
        bytes.extend(7u32.to_le_bytes());
        bytes.extend(91u64.to_le_bytes());
        assert_eq!(
            default_finish(&bytes),
            Ok(Some(oh_dbpf::Tgi {
                type_id: FINISH_TYPE,
                group: 7,
                instance: 91
            }))
        );
        bytes.pop();
        assert_eq!(default_finish(&bytes), Err(Error::Truncated));
    }

    #[test]
    fn reads_the_build_fields_after_the_product_block() {
        for product in [2, 5, 9, 12, 15] {
            let parsed = parse(&wall(2, product)).unwrap();
            assert_eq!(parsed.name, "Normal");
            assert_eq!((parsed.kind, parsed.flags, parsed.shape), (10, 0x1FDCF, 5));
            assert_eq!(parsed.tail, [7, 4, 1, 0x11]);
        }
        assert_eq!(parse(&wall(1, 12)).unwrap().flags, 0x1FDCF | 0xE000);
        let bytes = wall(2, 12);
        assert_eq!(parse(&bytes[..bytes.len() - 1]), Err(Error::Truncated));
        let mut empty = bytes.clone();
        empty[4] = 0;
        assert_eq!(parse(&empty), Err(Error::NoReferences));
    }

    #[test]
    fn a_floor_finish_skips_inline_presets_and_reads_the_surface_from_version_thirteen() {
        let prefix = wall(2, 15);
        let mut bytes = [13u32, 0, 20, 1]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>();
        bytes.extend([1, 2, 0, 0, 0, 12, 34]);
        bytes.extend([71u32, 9, 73, 3].into_iter().flat_map(u32::to_le_bytes));
        bytes.extend(&prefix[16..prefix.len() - 32]);
        bytes.extend([1u32, 0, 2].into_iter().flat_map(u32::to_le_bytes));
        bytes.extend(text("test"));
        bytes.extend([6u32, 0].into_iter().flat_map(u32::to_le_bytes));
        let offset = bytes.len() as u32 - 8;
        bytes[4..8].copy_from_slice(&offset.to_le_bytes());
        bytes.extend(1u32.to_le_bytes());
        let model = oh_dbpf::Tgi {
            type_id: crate::types::VPXY,
            group: 0,
            instance: 49,
        };
        bytes.extend(model.type_id.to_le_bytes());
        bytes.extend(model.group.to_le_bytes());
        bytes.extend(model.instance.to_le_bytes());
        let product = parse_finish(&bytes).unwrap();
        assert_eq!((product.kind, product.category, product.surface), (1, 2, 6));
        assert_eq!(product.material, "test");
        let object = crate::objd::finish_product(&bytes).unwrap();
        assert_eq!(object.model_link, Some(model));
        let finish = object.finish.unwrap();
        assert_eq!(object.preset_ids, [71]);
        assert_eq!((finish.kind, finish.category), (1, 2));
        assert_eq!(
            finish.presets,
            [crate::objd::FinishPreset {
                subsort: 9,
                group: 73,
                order: 3
            }]
        );
        bytes[0] = 12;
        assert_eq!(parse_finish(&bytes).unwrap().surface, 0);
        bytes.pop();
        assert!(parse_finish(&bytes).is_err());
    }

    #[test]
    fn paint_brush_reads_the_texture_key_and_optional_surface_after_the_brush() {
        let prefix = wall(2, 12);
        for version in 2..=4u32 {
            let mut bytes = version.to_le_bytes().to_vec();
            bytes.extend(1u32.to_le_bytes());
            bytes.extend(&prefix[16..prefix.len() - 32]);
            bytes.extend([0; 41]);
            bytes.extend([7u32, 3, 5, 6].into_iter().flat_map(u32::to_le_bytes));
            if version >= 3 {
                bytes.extend(19u32.to_le_bytes());
            }
            if version >= 4 {
                bytes.extend(1u32.to_le_bytes());
            }
            let (texture, surface) = parse_terrain_brush(&bytes).unwrap();
            assert_eq!(
                (texture.type_id, texture.group, texture.instance),
                (7, 3, (6 << 32) | 5)
            );
            assert_eq!(surface, if version >= 3 { 19 } else { 0 });
            bytes.pop();
            assert!(parse_terrain_brush(&bytes).is_err());
        }
    }

    #[test]
    fn special_wall_instances_are_lowercase_fnv_names() {
        let fnv = |s: &str| {
            s.bytes().fold(0xCBF2_9CE4_8422_2325u64, |h, b| {
                h.wrapping_mul(0x0100_0000_01B3) ^ u64::from(b.to_ascii_lowercase())
            })
        };
        assert_eq!(fnv("Pool"), POOL);
        assert_eq!(fnv("Fountain"), FOUNTAIN);
        assert_eq!(fnv("Deck"), DECK);
        assert_eq!(fnv("Foundation"), FOUNDATION);
        assert_eq!(fnv("Platform"), PLATFORM);
    }
}
