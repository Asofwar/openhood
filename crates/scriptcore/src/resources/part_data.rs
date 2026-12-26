//! CAS part presets. The public list is indexed from zero, but
//! ownership queries resolve a persistent preset identifier.

use std::{ffi::c_void, ptr::null_mut};

use oh_assets::cas_catalog;
use oh_formats::{casp, types};

use super::{managed_key, player_vfs, preset_xml::material_xml, task_string, user_presets};

const USER_ID: u32 = 0x0080_0000;

struct Presets<'a> {
    embedded: &'a [casp::Preset<'a>],
    user: &'a [user_presets::Preset],
}

impl Presets<'_> {
    fn count(&self) -> u32 {
        (self.embedded.len() + self.user.len()) as u32
    }

    fn id(&self, index: usize) -> Option<u32> {
        if let Some(preset) = self.embedded.get(index) {
            return Some(preset.marker);
        }
        self.user
            .get(index - self.embedded.len())
            .map(|preset| preset.id)
    }

    fn is_user(&self, id: u32) -> bool {
        id & USER_ID != 0 && self.user.iter().any(|preset| preset.id == id)
    }

    fn xml(&self, index: usize) -> Option<Vec<u16>> {
        if let Some(preset) = self.embedded.get(index) {
            return Some(material_xml(preset.xml_utf16le));
        }
        self.user
            .get(index - self.embedded.len())
            .map(|preset| preset.xml.clone())
    }
}

fn with_presets<R>(bytes: [u8; 16], read: impl FnOnce(Presets<'_>) -> R) -> Option<R> {
    let key = managed_key(bytes);
    if key.type_id != types::CASP {
        return None;
    }
    // This service reads the exact resource. The reduced group used for
    // catalog metadata would incorrectly expose other parts' designs.
    let vfs = player_vfs().ok()?;
    let bytes = vfs.read(&vfs.get(&key)?).ok()?;
    let part = cas_catalog::load(vfs, key, &bytes).ok()?;
    Some(read(Presets {
        embedded: &part.presets,
        user: &user_presets::for_part(key),
    }))
}

/// The retail resource service starts with debug key-name maps disabled.
/// It labels even an unknown part by the two halves of its instance.
fn instance_label(key: [u8; 16]) -> String {
    let id = managed_key(key).instance;
    format!("{:08x}'{:08x}", id >> 32, id as u32)
}

pub(crate) fn name(key: [u8; 16]) -> *mut c_void {
    let units = instance_label(key).encode_utf16().collect::<Vec<_>>();
    task_string(&units, 0u16).map_or(null_mut(), |s| s.cast())
}

pub(crate) fn count(key: [u8; 16]) -> u32 {
    with_presets(key, |rows| rows.count()).unwrap_or_default()
}

pub(crate) fn id(key: [u8; 16], index: u32) -> u32 {
    with_presets(key, |rows| rows.id(index as usize))
        .flatten()
        .unwrap_or_default()
}

pub(crate) fn is_user(key: [u8; 16], id: u32) -> bool {
    with_presets(key, |rows| rows.is_user(id)).unwrap_or_default()
}

pub(crate) fn add(key: [u8; 16], preset: Option<Vec<u16>>) -> u32 {
    let Some(xml) = preset else { return 0 };
    with_presets(key, |rows| {
        let built_in = u32::try_from(rows.embedded.len()).ok()?;
        let (_, index) = user_presets::append(managed_key(key), xml, 0, 0)?;
        built_in.checked_add(index)
    })
    .flatten()
    .unwrap_or(u32::MAX)
}

pub(crate) fn remove(key: [u8; 16], id: u32) {
    // Validation of the part is independent of the ownership-query bit.
    // Only an exact match in its separate user section can be removed.
    let _ = with_presets(key, |_| user_presets::remove(managed_key(key), id));
}

pub(crate) fn text(key: [u8; 16], index: u32) -> *mut c_void {
    with_presets(key, |rows| rows.xml(index as usize))
        .flatten()
        .and_then(|units| task_string(&units, 0u16).ok())
        .map_or(null_mut(), |ptr| ptr.cast())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_appends_user_designs_and_preserves_the_stored_identifiers() {
        let embedded = [
            casp::Preset {
                xml_utf16le: &[b'x', 0],
                marker: 22,
            },
            casp::Preset {
                xml_utf16le: &[b'y', 0],
                marker: 1,
            },
        ];
        let original: Vec<u16> = "Проверка 🌲".encode_utf16().collect();
        let user = [user_presets::Preset {
            content_type: 0,
            subsort: 0,
            id: USER_ID | 42,
            xml: original.clone(),
        }];
        let rows = Presets {
            embedded: &embedded,
            user: &user,
        };
        assert_eq!(rows.count(), 3);
        assert_eq!(rows.id(0), Some(22));
        assert_eq!(rows.id(1), Some(1));
        assert_eq!(rows.id(2), Some(USER_ID | 42));
        assert_eq!(rows.id(3), None);
        assert_eq!(rows.xml(0), Some(vec![u16::from(b'x')]));
        assert_eq!(rows.xml(2), Some(original));
        assert_eq!(rows.xml(u32::MAX as usize), None);
        assert!(rows.is_user(USER_ID | 42));
        assert!(!rows.is_user(USER_ID | 41));
        assert!(!rows.is_user(2));
        assert!(!rows.is_user(22));
    }

    #[test]
    fn retail_name_is_independent_of_existence_type_and_group() {
        let mut key = [0xff; 16];
        key[8..].copy_from_slice(&0xabcd_ef01_0000_affe_u64.to_le_bytes());
        assert_eq!(instance_label(key), "abcdef01'0000affe");
        key[..8].fill(0);
        assert_eq!(instance_label(key), "abcdef01'0000affe");
        assert_eq!(instance_label([0; 16]), "00000000'00000000");
    }

    #[test]
    fn unknown_keys_have_no_preset_records() {
        assert_eq!(count([0; 16]), 0);
        assert_eq!(id([0; 16], 0), 0);
        assert!(!is_user([0; 16], USER_ID));
        assert!(text([0; 16], 0).is_null());
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_BOOT_SCRATCH"]
    fn the_mounted_catalog_returns_the_presets_of_each_installed_part() -> anyhow::Result<()> {
        use super::super::managed_key_bytes;
        let vfs = player_vfs()?;
        let mut tested = 0;
        let mut designs = 0;
        for row in vfs.iter_type(types::CASP) {
            if vfs.is_removed(&row)? {
                continue;
            }
            let key = row.tgi();
            let bytes = vfs.read(&row)?;
            // The game does not load a patched part whose model is absent.
            let Ok(part) = cas_catalog::load(vfs, key, &bytes) else {
                assert_eq!(count(managed_key_bytes(Some(key))), 0, "{key}");
                continue;
            };
            let input = managed_key_bytes(Some(key));
            let expected = part.presets.len() + user_presets::for_part(key).len();
            assert_eq!(count(input) as usize, expected, "{key}");
            assert_eq!(id(input, expected as u32), 0);
            for (n, preset) in part.presets.iter().enumerate() {
                assert_eq!(id(input, n as u32), preset.marker, "{key} #{n}");
                let xml = with_presets(input, |rows| rows.xml(n)).flatten().unwrap();
                assert!(!xml.is_empty(), "{key} #{n}");
                assert!(String::from_utf16(&xml).is_ok(), "{key} #{n}");
            }
            tested += 1;
            designs += expected;
        }
        assert!(tested > 0 && designs > 0);
        eprintln!("Checked {tested} parts with {designs} presets");
        Ok(())
    }
}
