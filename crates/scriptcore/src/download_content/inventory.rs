//! A world inventory has its own DBPF entry. Only local table members
//! belong to it. Global catalog references survive deletion unchanged.

use super::source::Reader;
use crate::save_resource_scope as scope;
use oh_dbpf::Tgi;

const INVENTORY: u32 = 0xb4dd_716b;

fn key(instance: u64) -> Tgi {
    Tgi {
        type_id: INVENTORY,
        group: 0,
        instance,
    }
}

/// Only the second offset is needed to release a stored inventory. A
/// broken dependency list must not prevent deletion of the envelope.
fn dependencies(data: &[u8]) -> Option<Vec<Tgi>> {
    let mut header = Reader(data);
    let _keys = header.u32()?;
    let start = header.u32()? as usize;
    if start < 16 {
        return None;
    }
    Reader(data.get(start..)?).table()
}

pub(crate) fn delete(instance: u64) -> i8 {
    let Some(owner) = scope::active_package().ok().flatten() else {
        return 0;
    };
    let resource = key(instance);
    let local = scope::with_resource(&resource, |data| Ok(dependencies(data)))
        .ok()
        .flatten()
        .flatten()
        .unwrap_or_default();
    i8::from(scope::delete_content(&owner, resource, &local))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deletion_reads_the_local_directory_even_if_other_sections_are_unavailable() {
        let local = key(0x1234_0000_5678_0000);
        let mut data = vec![0; 16];
        data[4..8].copy_from_slice(&16u32.to_le_bytes());
        data.extend(super::super::sim_storage::key_table(&[local]).unwrap());
        assert_eq!(dependencies(&data), Some(vec![local]));
        for i in 0..data.len() {
            assert!(dependencies(&data[..i]).is_none())
        }
        data[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(dependencies(&data).is_none());
    }
}
