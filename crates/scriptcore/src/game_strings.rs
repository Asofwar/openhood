//! GameHost string properties and the two distinct filename predicates.
use std::{collections::BTreeMap, ffi::c_void, sync::Mutex};

static STRINGS: Mutex<BTreeMap<u32, Vec<u16>>> = Mutex::new(BTreeMap::new());

pub(crate) fn set(key: u32, text: Option<Vec<u16>>) -> i8 {
    STRINGS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key, text.unwrap_or_default());
    1
}

pub(crate) fn get(key: u32) -> *mut c_void {
    let strings = STRINGS.lock().unwrap_or_else(|e| e.into_inner());
    let value = strings.get(&key).map_or(&[][..], Vec::as_slice);
    crate::resources::task_string(value, 0u16).map_or(std::ptr::null_mut(), |s| s.cast())
}

fn allowed(name: &[u16]) -> bool {
    !name.iter().any(|c| {
        matches!(
            c,
            0x3c | 0x3e | 0x3a | 0x5c | 0x2f | 0x22 | 0x7c | 0x2a | 0x3f
        )
    })
}

pub(crate) fn valid(name: &[u16]) -> bool {
    if name.len() >= 256
        || name.first() == Some(&46)
        || !name.iter().any(|c| !matches!(c, 32 | 46))
        || !allowed(name)
    {
        return false;
    }
    // Match the base up to the first dot. Only trailing horizontal blanks
    // are removed. Leading blanks remain significant.
    let stem = name.split(|&c| c == 46).next().unwrap_or_default();
    let stem = String::from_utf16_lossy(stem);
    let stem = stem.trim_end_matches([' ', '\t']).to_ascii_lowercase();
    !matches!(stem.as_str(), "con" | "prn" | "aux" | "clock$" | "nul")
        && !matches!(
            stem.as_bytes(),
            [b'c', b'o', b'm', b'1'..=b'9'] | [b'l', b'p', b't', b'1'..=b'9']
        )
}

pub(crate) fn filename(name: Option<Vec<u16>>, complete: bool) -> i8 {
    i8::from(name.is_some_and(|v| if complete { valid(&v) } else { allowed(&v) }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checks_device_names_without_changing_the_character_predicate() {
        for bad in [
            "",
            ".world",
            " ... ",
            "PRN",
            "lPt8 .save",
            "Clock$\t.bak",
            "CoM1.extra.ext",
        ] {
            let v: Vec<_> = bad.encode_utf16().collect();
            assert!(allowed(&v));
            assert!(!valid(&v));
        }
        for good in [
            "комната 1.",
            "AUXb",
            "COM0",
            "LPT10",
            " con",
            "house.aux",
            "  .world",
        ] {
            assert!(valid(&good.encode_utf16().collect::<Vec<_>>()));
        }
        assert!(!allowed(&[92]));
        assert!(valid(&[97; 255]));
        assert!(!valid(&[97; 256]));
    }
}
