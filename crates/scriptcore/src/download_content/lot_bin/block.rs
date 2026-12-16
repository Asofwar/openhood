//! Common object and managed payload directories in an exported lot.
//! The object stream has a short version and two distinct key tables.
//! The script resource has only one offset, followed by script bytes.

use super::{sim_storage::key_table, source::Reader};
use oh_dbpf::Tgi;

pub(super) const HEADER: u32 = 0xd063_545b;
pub(super) const OBJECTS: u32 = 0x34e5_247c;
pub(super) const SCRIPT: u32 = 0x94ec_4b54;
pub(super) const KEYS: u32 = 0x05ed_1226;

pub(super) fn key(type_id: u32, instance: u64) -> Tgi {
    Tgi {
        type_id,
        group: 0,
        instance,
    }
}

pub(super) struct Block<'a> {
    pub bytes: &'a [u8],
    pub global: Vec<Tgi>,
    pub local: Vec<Tgi>,
}

impl<'a> Block<'a> {
    pub fn read(bytes: &'a [u8], objects: bool) -> Option<Self> {
        let mut header = Reader(bytes);
        if objects && header.u16()? != 1 {
            return None;
        }
        let start = header.u32()? as usize;
        let mut table = Reader(bytes.get(start..)?);
        let global = table.table()?;
        let local = if objects { table.table()? } else { Vec::new() };
        Some(Self {
            bytes: bytes.get((if objects { 6 } else { 4 })..start)?,
            global,
            local,
        })
    }

    pub fn encode(&self, objects: bool) -> Option<Vec<u8>> {
        let mut data = Vec::new();
        if objects {
            data.extend(1u16.to_le_bytes())
        }
        let start = data.len().checked_add(4)?.checked_add(self.bytes.len())?;
        data.extend(u32::try_from(start).ok()?.to_le_bytes());
        data.extend(self.bytes);
        data.extend(key_table(&self.global)?);
        if objects {
            data.extend(key_table(&self.local)?)
        }
        Some(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn object_keys_follow_the_stream_at_a_resource_relative_offset() {
        let obj = Block {
            bytes: &[0, 1, 2, 3],
            global: vec![key(7, 5)],
            local: vec![key(7, 6)],
        };
        let bytes = obj.encode(true).unwrap();
        assert_eq!(bytes[..6], [1, 0, 10, 0, 0, 0]);
        let result = Block::read(&bytes, true).unwrap();
        assert_eq!(result.bytes, obj.bytes);
        assert_eq!(result.global, obj.global);
        assert_eq!(result.local, obj.local);
        for i in 0..bytes.len() {
            assert!(Block::read(&bytes[..i], true).is_none())
        }
    }

    #[test]
    fn managed_block_starts_directly_after_the_offset() {
        let data = Block {
            bytes: &[5, 7],
            global: vec![],
            local: vec![],
        }
        .encode(false)
        .unwrap();
        assert_eq!(data, [6, 0, 0, 0, 5, 7, 0, 0, 0, 0]);
        assert_eq!(Block::read(&data, false).unwrap().bytes, [5, 7]);
    }
}
