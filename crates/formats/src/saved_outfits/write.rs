//! Inverse of standalone(). Other world services share the key table,
//! so key IDs already present in the source cannot be reordered.
use super::{parse_key_ids, whole_outfits, Error, Reader, BLOCK_MAGIC, NEWEST_CHUNK, WIDE_OUTFIT};
use oh_dbpf::Tgi;
use std::collections::BTreeMap;

/// Builds Sim service chunks, retaining the original ID width and footer.
pub struct OutfitWriter {
    table: Vec<u8>,
    footer: Vec<u8>,
    by_key: BTreeMap<Tgi, u32>,
    next: Option<u32>,
    wide: bool,
    count_at: usize,
    count: u32,
}

impl OutfitWriter {
    /// Use a wide v3 table for a world without an existing Sim service.
    pub fn new(table: Option<&[u8]>) -> Result<Self, Error> {
        let data = table.unwrap_or(&[3, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]);
        let ids = parse_key_ids(data)?;
        let wide = ids.wide;
        let count_at = if data[0] == 3 { 3 } else { 2 };
        let count = u32::try_from(ids.keys.len()).map_err(|_| Error::Invalid("world key count"))?;
        let end = count_at + 4 + ids.keys.len() * if wide { 20 } else { 18 };
        let mut by_key = BTreeMap::<Tgi, u32>::new();
        let next = ids
            .keys
            .keys()
            .max()
            .map_or(Some(0), |id| id.checked_add(1));
        for (id, key) in ids.keys {
            by_key
                .entry(key)
                .and_modify(|old| *old = (*old).min(id))
                .or_insert(id);
        }
        Ok(Self {
            table: data[..end].to_vec(),
            footer: data[end..].to_vec(),
            by_key,
            next,
            wide,
            count_at,
            count,
        })
    }

    fn write_id(&mut self, out: &mut Vec<u8>, key: Tgi) -> Result<(), Error> {
        let new = !self.by_key.contains_key(&key);
        let id = if new {
            self.next
                .ok_or(Error::Invalid("world key space exhausted"))?
        } else {
            self.by_key[&key]
        };
        let bytes = id.to_le_bytes();
        let field = if self.wide {
            &bytes[..]
        } else {
            u16::try_from(id).map_err(|_| Error::Invalid("narrow world key space exhausted"))?;
            &bytes[..2]
        };
        if new {
            self.count = self
                .count
                .checked_add(1)
                .ok_or(Error::Invalid("world key count"))?;
            self.next = id.checked_add(1);
            self.table.extend(key.type_id.to_le_bytes());
            self.table.extend(key.group.to_le_bytes());
            self.table.extend(key.instance.to_le_bytes());
            self.table.extend(field);
            self.by_key.insert(key, id);
        }
        out.extend(field);
        Ok(())
    }

    /// Strip each standalone SIMO's local IGT table and encode its dependencies
    /// as references into the retained world table.
    pub fn chunk<'a>(
        &mut self,
        outfits: impl IntoIterator<Item = (Tgi, &'a [u8])>,
    ) -> Result<Vec<u8>, Error> {
        let mut result = NEWEST_CHUNK.to_le_bytes().to_vec();
        result.extend(0u32.to_le_bytes());
        let mut count = 0u32;
        for (key, data) in outfits {
            let mut input = Reader(data, "outfit to save");
            let wide = input.word()? >= WIDE_OUTFIT;
            let size = input.word()? as usize;
            input.skip(size)?;
            let body = &data[..data.len() - input.0.len()];
            let keys = if wide {
                input.short()?
            } else {
                u16::from(input.byte()?)
            };
            if input.0.len() != usize::from(keys) * 16 {
                return Err(Error::Invalid("standalone outfit key count"));
            }
            self.write_id(&mut result, key)?;
            result.extend(BLOCK_MAGIC.to_le_bytes());
            let width = if wide { 2 } else { 1 };
            result.extend(
                u32::try_from(body.len() + width)
                    .map_err(|_| Error::Invalid("outfit size"))?
                    .to_le_bytes(),
            );
            result.extend(body);
            result.extend(&[0u8; 2][..width]);
            result.extend(keys.to_le_bytes());
            for _ in 0..keys {
                let instance = u64::from_le_bytes(
                    input
                        .take(8)?
                        .try_into()
                        .map_err(|_| Error::Truncated("outfit key"))?,
                );
                let group = input.word()?;
                let type_id = input.word()?;
                self.write_id(
                    &mut result,
                    Tgi {
                        instance,
                        group,
                        type_id,
                    },
                )?;
            }
            count = count.checked_add(1).ok_or(Error::Invalid("outfit count"))?;
        }
        result[4..8].copy_from_slice(&count.to_le_bytes());
        Ok(result)
    }

    /// Replaces the outfits that end a [`super::WHOLE_STREAM`]. The caches
    /// before them stay as they are.
    pub fn whole_stream<'a>(
        &mut self,
        original: &[u8],
        outfits: impl IntoIterator<Item = (Tgi, &'a [u8])>,
    ) -> Result<Vec<u8>, Error> {
        let end = whole_outfits(original)?.0.len();
        let mut result = original[..original.len() - end].to_vec();
        // A chunk differs only by the version before its count.
        result.extend(&self.chunk(outfits)?[4..]);
        Ok(result)
    }

    /// Finalize the table after encoding every chunk.
    pub fn finish(mut self) -> Vec<u8> {
        self.table[self.count_at..self.count_at + 4].copy_from_slice(&self.count.to_le_bytes());
        self.table.extend(self.footer);
        self.table
    }
}
