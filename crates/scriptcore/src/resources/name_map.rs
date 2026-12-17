//! Display names indexed by the full resource instance, shared with SACS.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

fn take<const N: usize>(bytes: &mut &[u8]) -> Option<[u8; N]> {
    let result = bytes.get(..N)?.try_into().ok()?;
    *bytes = &bytes[N..];
    Some(result)
}

fn rows(mut bytes: &[u8]) -> Option<Vec<(u64, String)>> {
    if u32::from_le_bytes(take(&mut bytes)?) != 1 {
        return None;
    }
    let count = u32::from_le_bytes(take(&mut bytes)?) as usize;
    if count > bytes.len() / 12 {
        return None;
    }
    let mut names = Vec::new();
    for _ in 0..count {
        let id = u64::from_le_bytes(take(&mut bytes)?);
        let n = u32::from_le_bytes(take(&mut bytes)?) as usize;
        let text = bytes.get(..n)?;
        let name = text
            .iter()
            .copied()
            .take_while(|&c| c != 0)
            .map(char::from)
            .collect();
        names.push((id, name));
        bytes = &bytes[n..];
    }
    Some(names)
}

pub(crate) fn mapped(instance: u64) -> Option<&'static str> {
    static KEYS: OnceLock<HashMap<u64, (i32, String)>> = OnceLock::new();
    let vfs = super::player_vfs().ok().or_else(super::catalog_index)?;
    let names = KEYS.get_or_init(|| {
        let mut names = HashMap::<u64, (i32, String)>::new();
        let _ = vfs.visit_physical_type(oh_formats::types::NMAP, |priority, _, bytes| {
            let Some(entries) = bytes.ok().and_then(|data| rows(&data)) else {
                return;
            };
            for (id, text) in entries {
                if names.get(&id).map_or(true, |(old, _)| priority > *old) {
                    names.insert(id, (priority, text));
                }
            }
        });
        names
    });
    names.get(&instance).map(|(_, text)| text.as_str())
}

pub(crate) fn simulation_name(key: [u8; 16]) -> *mut c_void {
    let text = mapped(super::managed_key(key).instance).unwrap_or("Key not found");
    let units: Vec<_> = text.encode_utf16().collect();
    super::task_string(&units, 0u16).map_or(std::ptr::null_mut(), |p| p.cast())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_maps_distinguish_the_high_word_and_reject_truncation() {
        let mut bytes = vec![];
        for word in [1u32, 2, 9, 1, 1] {
            bytes.extend(word.to_le_bytes());
        }
        bytes.push(b'x');
        for word in [9u32, 0, 4] {
            bytes.extend(word.to_le_bytes());
        }
        bytes.extend(b"ok\0z");
        assert_eq!(
            rows(&bytes),
            Some(vec![(0x1_0000_0009, "x".to_owned()), (9, "ok".to_owned())])
        );
        for end in 0..bytes.len() {
            assert_eq!(rows(&bytes[..end]), None);
        }
    }
}
