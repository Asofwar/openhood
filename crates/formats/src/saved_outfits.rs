//! Outfits a saved world keeps in its Sim service stream.
//!
//! TS3W does not store a saved Sim's outfits as separate SIMO resources.
//! The Sim service writes them into chunks `342779A7:00000000:0003000N` and
//! replaces each outfit's key table with ids from the world key table
//! `05ED1226:00BBB9D2:0000000000000001`. On load it registers every outfit
//! under its SIMO key, so later lookups of that key succeed.
//!
//! An installed world keeps the outfits of its residents the same way. The
//! worlds of 2009 and 2010 hold the whole stream in one resource.

use std::collections::HashMap;

use oh_dbpf::Tgi;

use crate::sim_presets::Error;

mod write;
pub use write::OutfitWriter;

/// Type of the Sim service stream resources.
pub const STREAM_TYPE: u32 = 0x3427_79A7;
/// Instance of the older stream, which holds everything in one resource.
pub const WHOLE_STREAM: u64 = 1;
/// Instance whose presence tells that the stream is split into resources.
pub const PRESET_CHUNK: u64 = 0x2_0001;
/// Instance of the first outfit chunk; later chunks follow without gaps.
pub const FIRST_OUTFIT_CHUNK: u64 = 0x3_0001;
/// The world key table that resolves the ids in the stream.
pub const KEY_TABLE: Tgi = Tgi {
    type_id: 0x05ED_1226,
    group: 0x00BB_B9D2,
    instance: 1,
};

const BLOCK_MAGIC: u32 = 0x0D16_0D16;
const OLDEST_CHUNK: u32 = 7;
const NEWEST_CHUNK: u32 = 8;
/// The only version of a [`WHOLE_STREAM`] that the installed worlds use.
const WHOLE_VERSION: u32 = 7;
const WIDE_OUTFIT: u32 = 21;

/// Resource keys by the ids a stream stores in their place.
#[derive(Debug)]
pub struct KeyIds {
    keys: HashMap<u32, Tgi>,
    wide: bool,
}

impl KeyIds {
    /// Every key in the table, in no particular order.
    pub fn keys(&self) -> impl Iterator<Item = Tgi> + '_ {
        self.keys.values().copied()
    }

    fn key(&self, id: u32) -> Result<Tgi, Error> {
        self.keys
            .get(&id)
            .copied()
            .ok_or(Error::Invalid("Sim service key id"))
    }
}

/// Reads a key table of versions 1 through 3. Version 3 adds a byte that selects u32 ids instead of u16.
pub fn parse_key_ids(data: &[u8]) -> Result<KeyIds, Error> {
    let mut reader = Reader(data, "key table");
    let version = reader.short()?;
    if !(1..=3).contains(&version) {
        return Err(Error::Version {
            format: "key table",
            version: u32::from(version),
        });
    }
    let wide = version == 3 && reader.byte()? != 0;
    let mut keys = HashMap::new();
    for _ in 0..reader.word()? {
        let key = reader.tgi()?;
        let id = reader.id(wide)?;
        if keys.insert(id, key).is_some() {
            return Err(Error::Invalid("duplicate key table id"));
        }
    }
    if version > 1 {
        let extra = reader.word()? as usize;
        reader.skip(extra.checked_mul(2).ok_or(Error::Truncated("key table"))?)?;
    }
    if !reader.0.is_empty() {
        return Err(Error::Invalid("key table length"));
    }
    Ok(KeyIds { keys, wide })
}

/// Reads one outfit chunk and rebuilds each outfit as a standalone SIMO.
pub fn parse_outfit_chunk(data: &[u8], ids: &KeyIds) -> Result<Vec<(Tgi, Vec<u8>)>, Error> {
    let mut reader = Reader(data, "Sim service outfit chunk");
    let version = reader.word()?;
    if !(OLDEST_CHUNK..=NEWEST_CHUNK).contains(&version) {
        return Err(Error::Version {
            format: "Sim service outfit chunk",
            version,
        });
    }
    outfits(reader, ids)
}

/// Reads the outfits of a [`WHOLE_STREAM`]. The compiled presets and the parts
/// before them only fill caches of the original.
pub fn parse_whole_stream(data: &[u8], ids: &KeyIds) -> Result<Vec<(Tgi, Vec<u8>)>, Error> {
    outfits(whole_outfits(data)?, ids)
}

/// The end of a [`WHOLE_STREAM`] that holds the outfits.
fn whole_outfits(data: &[u8]) -> Result<Reader<'_>, Error> {
    let mut reader = Reader(data, "Sim service stream");
    let version = reader.word()?;
    if version != WHOLE_VERSION {
        return Err(Error::Version {
            format: "Sim service stream",
            version,
        });
    }
    let parts = reader.word()? as usize;
    reader.skip(parts)?;
    let version = reader.word()?;
    if !(1..=2).contains(&version) {
        return Err(Error::Version {
            format: "Sim service presets",
            version,
        });
    }
    let presets = reader.word()? as usize;
    reader.skip(presets)?;
    Ok(reader)
}

/// Reads the counted outfits that end a stream.
fn outfits(mut reader: Reader<'_>, ids: &KeyIds) -> Result<Vec<(Tgi, Vec<u8>)>, Error> {
    let count = reader.word()?;
    let mut outfits = Vec::new();
    for _ in 0..count {
        let key = ids.key(reader.id(ids.wide)?)?;
        // An older block starts with its size and counts its keys in a byte.
        let first = reader.word()?;
        let marked = first == BLOCK_MAGIC;
        let size = if marked { reader.word()? } else { first };
        let body = reader.take(size as usize)?;
        let count = if marked {
            reader.short()?
        } else {
            u16::from(reader.byte()?)
        };
        let mut keys = Vec::new();
        for _ in 0..count {
            keys.push(ids.key(reader.id(ids.wide)?)?);
        }
        outfits.push((key, standalone(body, &keys)?));
    }
    if !reader.0.is_empty() {
        return Err(Error::Invalid("Sim service outfit chunk length"));
    }
    Ok(outfits)
}

/// Puts the stream's key list into the outfit's own, empty key table.
fn standalone(body: &[u8], keys: &[Tgi]) -> Result<Vec<u8>, Error> {
    let mut header = Reader(body, "saved SIMO header");
    let version = header.word()?;
    let offset = header.word()? as usize;
    let fixed = 8usize
        .checked_add(offset)
        .ok_or(Error::Truncated("saved SIMO"))?;
    let (head, table) = body
        .split_at_checked(fixed)
        .ok_or(Error::Truncated("saved SIMO"))?;
    let wide = version >= WIDE_OUTFIT;
    let empty: &[u8] = if wide { &[0, 0] } else { &[0] };
    if table != empty {
        return Err(Error::Invalid("saved SIMO keeps its own key table"));
    }
    let mut out = head.to_vec();
    if wide {
        let count =
            u16::try_from(keys.len()).map_err(|_| Error::Invalid("saved SIMO key count"))?;
        out.extend_from_slice(&count.to_le_bytes());
    } else {
        out.push(u8::try_from(keys.len()).map_err(|_| Error::Invalid("saved SIMO key count"))?);
    }
    for key in keys {
        out.extend_from_slice(&key.instance.to_le_bytes());
        out.extend_from_slice(&key.group.to_le_bytes());
        out.extend_from_slice(&key.type_id.to_le_bytes());
    }
    Ok(out)
}

struct Reader<'a>(&'a [u8], &'static str);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], Error> {
        let (head, tail) = self
            .0
            .split_at_checked(count)
            .ok_or(Error::Truncated(self.1))?;
        self.0 = tail;
        Ok(head)
    }
    fn skip(&mut self, count: usize) -> Result<(), Error> {
        self.take(count).map(|_| ())
    }
    fn byte(&mut self) -> Result<u8, Error> {
        Ok(self.take(1)?[0])
    }
    fn short(&mut self) -> Result<u16, Error> {
        Ok(u16::from_le_bytes(
            self.take(2)?.try_into().unwrap_or_default(),
        ))
    }
    fn word(&mut self) -> Result<u32, Error> {
        Ok(u32::from_le_bytes(
            self.take(4)?.try_into().unwrap_or_default(),
        ))
    }
    fn id(&mut self, wide: bool) -> Result<u32, Error> {
        if wide {
            self.word()
        } else {
            self.short().map(u32::from)
        }
    }
    fn tgi(&mut self) -> Result<Tgi, Error> {
        let type_id = self.word()?;
        let group = self.word()?;
        let instance = u64::from_le_bytes(self.take(8)?.try_into().unwrap_or_default());
        Ok(Tgi {
            type_id,
            group,
            instance,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{sim_presets, types};

    const OUTFIT: Tgi = Tgi {
        type_id: types::SIMO,
        group: 0,
        instance: 0x579A_1760_AF38_8E0A,
    };
    const PART: Tgi = Tgi {
        type_id: 0x034A_EECB,
        group: 0,
        instance: 0x1122_3344_5566_7788,
    };

    fn key_table(wide: bool, rows: &[(Tgi, u32)]) -> Vec<u8> {
        let mut out = vec![3, 0, u8::from(wide)];
        out.extend_from_slice(&(rows.len() as u32).to_le_bytes());
        for (key, id) in rows {
            out.extend_from_slice(&key.type_id.to_le_bytes());
            out.extend_from_slice(&key.group.to_le_bytes());
            out.extend_from_slice(&key.instance.to_le_bytes());
            if wide {
                out.extend_from_slice(&id.to_le_bytes());
            } else {
                out.extend_from_slice(&(*id as u16).to_le_bytes());
            }
        }
        out.extend_from_slice(&0u32.to_le_bytes());
        out
    }

    /// A version 21 outfit body: no XML, a male adult, one CAS part at key 0.
    fn outfit_body() -> Vec<u8> {
        let mut body = Vec::new();
        // No XML presets, then eight reserved bytes.
        body.extend_from_slice(&[0; 12]);
        // Three body weights and a reserved word.
        body.extend_from_slice(&[0; 16]);
        for word in [0x20u32, 0x1000, 1, 0] {
            body.extend_from_slice(&word.to_le_bytes());
        }
        // No skin tone, then position, muscle, breast, three hair colors,
        // eight reserved bytes and an empty fur map key.
        body.extend_from_slice(&u16::MAX.to_le_bytes());
        body.extend_from_slice(&[0; 12 + 12 + 8 + 16]);
        // One part at key 0 in category 2 without materials.
        body.push(1);
        body.extend_from_slice(&0u16.to_le_bytes());
        body.extend_from_slice(&2u32.to_le_bytes());
        body.push(0);
        // Separator and no face blends.
        body.extend_from_slice(&[0, 0]);
        body
    }

    fn saved_block(body: &[u8]) -> Vec<u8> {
        let mut block = 21u32.to_le_bytes().to_vec();
        block.extend_from_slice(&(body.len() as u32).to_le_bytes());
        block.extend_from_slice(body);
        block.extend_from_slice(&0u16.to_le_bytes());
        block
    }

    fn chunk(block: &[u8], outfit_id: u32, key_ids: &[u32]) -> Vec<u8> {
        let mut out = 8u32.to_le_bytes().to_vec();
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&outfit_id.to_le_bytes());
        out.extend_from_slice(&BLOCK_MAGIC.to_le_bytes());
        out.extend_from_slice(&(block.len() as u32).to_le_bytes());
        out.extend_from_slice(block);
        out.extend_from_slice(&(key_ids.len() as u16).to_le_bytes());
        for id in key_ids {
            out.extend_from_slice(&id.to_le_bytes());
        }
        out
    }

    #[test]
    fn streaming_rewrite_keeps_old_key_ids_and_the_table_footer() -> Result<(), Error> {
        for wide in [false, true] {
            let mut original = key_table(wide, &[(PART, 73)]);
            original.truncate(original.len() - 4);
            original.extend([1, 0, 0, 0, 7, 0]);
            let mut writer = OutfitWriter::new(Some(&original))?;
            let outfit = standalone(&saved_block(&outfit_body()), &[PART, PART])?;
            let chunk = writer.chunk([(OUTFIT, outfit.as_slice())])?;
            let table = writer.finish();
            let ids = parse_key_ids(&table)?;
            assert!(table.ends_with(&[1, 0, 0, 0, 7, 0]));
            assert_eq!(ids.key(73)?, PART);
            assert_eq!(ids.key(74)?, OUTFIT);
            assert_eq!(parse_outfit_chunk(&chunk, &ids)?, [(OUTFIT, outfit)]);
        }
        Ok(())
    }

    #[test]
    fn wide_ids_resolve_outfit_and_part_keys() -> Result<(), Error> {
        let ids = parse_key_ids(&key_table(true, &[(OUTFIT, 0x41A5), (PART, 0x3701)]))?;
        let outfits = parse_outfit_chunk(
            &chunk(&saved_block(&outfit_body()), 0x41A5, &[0x3701]),
            &ids,
        )?;
        assert_eq!(outfits.len(), 1);
        assert_eq!(outfits[0].0, OUTFIT);
        let outfit = sim_presets::parse_simo(&outfits[0].1)?;
        assert_eq!(outfit.version, 21);
        assert_eq!(outfit.parts.len(), 1);
        assert_eq!(outfit.parts[0].key, Some(PART));
        Ok(())
    }

    /// An outfit block as the installed worlds keep it: version 20, no marker.
    fn old_block(outfit_id: u32, key_ids: &[u32]) -> Vec<u8> {
        let body = [20u32, 4, 0x7777].map(u32::to_le_bytes).concat();
        let mut out = outfit_id.to_le_bytes().to_vec();
        out.extend_from_slice(&(body.len() as u32 + 1).to_le_bytes());
        out.extend_from_slice(&body);
        out.extend_from_slice(&[0, key_ids.len() as u8]);
        for id in key_ids {
            out.extend_from_slice(&id.to_le_bytes());
        }
        out
    }

    #[test]
    fn unmarked_blocks_count_their_keys_in_a_byte() -> Result<(), Error> {
        let ids = parse_key_ids(&key_table(true, &[(OUTFIT, 1), (PART, 2)]))?;
        let mut data = [7u32, 1].map(u32::to_le_bytes).concat();
        data.extend(old_block(1, &[2, 2]));
        let outfits = parse_outfit_chunk(&data, &ids)?;
        assert_eq!(outfits.len(), 1);
        let (key, bytes) = &outfits[0];
        assert_eq!(*key, OUTFIT);
        // The head of the outfit, then its own table with both keys.
        assert_eq!(bytes.len(), 12 + 1 + 2 * 16);
        assert_eq!(bytes[12], 2);
        assert_eq!(bytes[13..21], PART.instance.to_le_bytes());
        Ok(())
    }

    #[test]
    fn a_whole_stream_ends_with_its_outfits() -> Result<(), Error> {
        let ids = parse_key_ids(&key_table(true, &[(OUTFIT, 1), (PART, 2)]))?;
        let mut data = [7u32, 3].map(u32::to_le_bytes).concat();
        data.extend([9, 9, 9]);
        data.extend([2u32, 5].map(u32::to_le_bytes).concat());
        data.extend([8; 5]);
        data.extend(1u32.to_le_bytes());
        data.extend(old_block(1, &[2]));
        let outfits = parse_whole_stream(&data, &ids)?;
        assert_eq!(outfits.len(), 1);
        assert_eq!(outfits[0].0, OUTFIT);
        assert!(parse_whole_stream(&data[..data.len() - 1], &ids).is_err());

        // New outfits take the place of the old ones, the rest stays.
        let table = key_table(true, &[(OUTFIT, 1), (PART, 2)]);
        let mut writer = OutfitWriter::new(Some(&table))?;
        let added = Tgi {
            instance: 9,
            ..OUTFIT
        };
        let kept = outfits[0].1.clone();
        let written = writer.whole_stream(&data, [(OUTFIT, &kept[..]), (added, &kept)])?;
        let ids = parse_key_ids(&writer.finish())?;
        assert_eq!(written[..24], data[..24]);
        assert_eq!(
            parse_whole_stream(&written, &ids)?,
            [(OUTFIT, kept.clone()), (added, kept)]
        );
        data[0] = 6;
        assert!(parse_whole_stream(&data, &ids).is_err());
        Ok(())
    }

    #[test]
    fn narrow_key_tables_use_short_ids() -> Result<(), Error> {
        let ids = parse_key_ids(&key_table(false, &[(PART, 7)]))?;
        assert!(!ids.wide);
        assert_eq!(ids.key(7)?, PART);
        Ok(())
    }

    #[test]
    fn malformed_streams_are_rejected() -> Result<(), Error> {
        let ids = parse_key_ids(&key_table(true, &[(OUTFIT, 1), (PART, 2)]))?;
        let good = chunk(&saved_block(&outfit_body()), 1, &[2]);
        assert!(parse_outfit_chunk(&chunk(&saved_block(&outfit_body()), 9, &[2]), &ids).is_err());
        let mut no_magic = good.clone();
        no_magic[12] ^= 1;
        assert!(parse_outfit_chunk(&no_magic, &ids).is_err());
        let mut old = good.clone();
        old[0] = 6;
        assert!(parse_outfit_chunk(&old, &ids).is_err());
        assert!(parse_outfit_chunk(&good[..good.len() - 1], &ids).is_err());
        let mut own_table = saved_block(&outfit_body());
        let end = own_table.len();
        own_table[end - 2] = 1;
        assert!(parse_outfit_chunk(&chunk(&own_table, 1, &[2]), &ids).is_err());
        let mut tail = key_table(true, &[(PART, 2)]);
        tail.push(0);
        assert!(parse_key_ids(&tail).is_err());
        Ok(())
    }
}
