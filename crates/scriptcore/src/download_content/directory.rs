//! A shared resource directory maps explicit ordinals to TGIs. Record order
//! is independent of the handle order consumed by the script stream.

use super::source::Reader;
use crate::resources;
use oh_dbpf::Tgi;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default, Clone, Debug, Eq, PartialEq)]
pub(super) struct Directory {
    pub keys: Vec<Tgi>,
    pub local: BTreeSet<u16>,
    pub wide: bool,
}
impl Directory {
    pub fn from_keys(keys: impl IntoIterator<Item = Tgi>) -> Option<Self> {
        let mut result = Self::default();
        let mut seen = BTreeSet::new();
        for key in keys {
            if seen.insert(key) {
                let index = u16::try_from(result.keys.len()).ok()?;
                if super::objects::local_key(&key) {
                    result.local.insert(index);
                }
                result.keys.push(key)
            }
        }
        Some(result)
    }

    pub fn owned(&self) -> impl Iterator<Item = Tgi> + '_ {
        self.local
            .iter()
            .filter_map(|&i| self.keys.get(usize::from(i)).copied())
    }

    pub fn read(data: &[u8]) -> Option<Self> {
        let mut r = Reader(data);
        let version = r.u16()?;
        if !(1..=3).contains(&version) {
            return None;
        }
        let wide = version == 3 && r.bytes::<1>()? != [0];
        let n = r.u32()? as usize;
        if n > r.0.len() / if wide { 20 } else { 18 } {
            return None;
        }
        let mut keys = BTreeMap::new();
        for _ in 0..n {
            let key = r.key()?;
            let handle = if wide { r.u32()? } else { u32::from(r.u16()?) };
            if handle as usize >= n || keys.insert(handle, key).is_some() {
                return None;
            }
        }
        let mut local = BTreeSet::new();
        if version >= 2 {
            let count = r.u32()? as usize;
            if count > r.0.len() / 2 {
                return None;
            }
            for _ in 0..count {
                let handle = r.u16()?;
                if usize::from(handle) >= n {
                    return None;
                }
                local.insert(handle);
            }
        }
        Some(Self {
            keys: keys.into_values().collect(),
            local,
            wide,
        })
    }

    pub fn encode(&self) -> Option<Vec<u8>> {
        let mut out = 3u16.to_le_bytes().to_vec();
        out.push(u8::from(self.wide));
        out.extend(u32::try_from(self.keys.len()).ok()?.to_le_bytes());
        for (index, &key) in self.keys.iter().enumerate() {
            out.extend(resources::managed_key_bytes(Some(key)));
            if self.wide {
                out.extend((index as u32).to_le_bytes())
            } else {
                out.extend(u16::try_from(index).ok()?.to_le_bytes())
            }
        }
        out.extend(u32::try_from(self.local.len()).ok()?.to_le_bytes());
        for &index in &self.local {
            if usize::from(index) >= self.keys.len() {
                return None;
            }
            out.extend(index.to_le_bytes())
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn handles_define_order_and_locality_for_short_and_wide_tables() {
        let a = Tgi {
            type_id: oh_formats::types::OBJD,
            group: 3,
            instance: 99,
        };
        let b = Tgi {
            type_id: oh_formats::types::SIMO,
            ..a
        };
        for wide in [false, true] {
            let mut table = Directory::from_keys([a, b, a]).unwrap();
            table.wide = wide;
            let mut bytes = table.encode().unwrap();
            let size = if wide { 20 } else { 18 };
            bytes[7..7 + size * 2].rotate_left(size);
            let restored = Directory::read(&bytes).unwrap();
            assert_eq!(restored, table);
            assert_eq!(restored.owned().collect::<Vec<_>>(), [b]);
            for i in 0..bytes.len() {
                assert!(Directory::read(&bytes[..i]).is_none())
            }
        }
    }
}
