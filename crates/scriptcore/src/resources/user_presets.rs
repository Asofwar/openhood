//! Read-only extensions to CASP variant lists. See docs/scriptcore/UserPresets.md.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use oh_dbpf::Tgi;
use oh_vfs::{ResourceRef, Vfs};

const USER_PRESETS: u32 = 0x0591_b1af;
const CAS_SECTION: u32 = 3;

pub(super) struct Preset {
    pub(super) id: u32,
    pub(super) xml: Vec<u16>,
}

struct Entry {
    resource: ResourceRef,
    variants: OnceLock<Vec<Preset>>,
}

struct Catalog<'a> {
    vfs: &'a Vfs,
    entries: BTreeMap<Tgi, Entry>,
}

impl<'a> Catalog<'a> {
    fn new(vfs: &'a Vfs) -> Self {
        let entries = vfs
            .iter_type(USER_PRESETS)
            .map(|resource| {
                (
                    resource.tgi(),
                    Entry {
                        resource,
                        variants: OnceLock::new(),
                    },
                )
            })
            .collect();
        Self { vfs, entries }
    }

    fn for_part(&self, part: Tgi) -> &[Preset] {
        let mut key = Tgi {
            type_id: USER_PRESETS,
            ..part
        };
        // Only a missing key triggers a group change. An empty list is final.
        let Some(entry) = self.entries.get(&key).or_else(|| {
            if key.group & 0xf000_0000 != 0 {
                return None;
            }
            key.group ^= 0x0800_0000;
            self.entries.get(&key)
        }) else {
            return &[];
        };
        entry.variants.get_or_init(|| {
            self.vfs
                .read(&entry.resource)
                .ok()
                .and_then(|bytes| decode(&bytes))
                .unwrap_or_default()
        })
    }
}

/// Only the additional variants, in the same order as in the mounted resource.
pub(super) fn for_part(key: Tgi) -> &'static [Preset] {
    static CATALOG: OnceLock<Catalog<'static>> = OnceLock::new();
    let Ok(vfs) = crate::resources::player_vfs() else {
        return &[];
    };
    CATALOG.get_or_init(|| Catalog::new(vfs)).for_part(key)
}

fn word(bytes: &mut &[u8]) -> Option<u32> {
    let (value, tail) = bytes.split_first_chunk::<4>()?;
    *bytes = tail;
    Some(u32::from_le_bytes(*value))
}

fn decode(mut bytes: &[u8]) -> Option<Vec<Preset>> {
    let version = word(&mut bytes)?;
    if !(1..=3).contains(&version) {
        return None;
    }
    if version == 3 {
        word(&mut bytes)?; // Next ID for edits, unused when reading.
    }
    let mut variants = Vec::new();
    let mut sequence = 0u32;
    for _ in 0..word(&mut bytes)? {
        let section = word(&mut bytes)?;
        if section >= 8 {
            return None;
        }
        let count = word(&mut bytes)?;
        if section == CAS_SECTION && count != 0 {
            variants.clear();
        }
        for _ in 0..count {
            let units = word(&mut bytes)? as usize;
            let (text, tail) = bytes.split_at_checked(units.checked_mul(2)?)?;
            bytes = tail;
            let id = if version == 3 {
                let id = word(&mut bytes)?;
                // An extra word and a byte follow the ID, with no alignment.
                bytes = bytes.get(5..)?;
                id
            } else {
                let id = 0x0080_0000 | (sequence & 0x007f_ffff);
                sequence = sequence.wrapping_add(1);
                id
            };
            if section == CAS_SECTION {
                let xml = text
                    .chunks_exact(2)
                    .map(|b| u16::from_le_bytes([b[0], b[1]]))
                    .collect();
                variants.push(Preset { id, xml });
            }
        }
        if version == 2 {
            let flags = word(&mut bytes)? as usize;
            bytes = bytes.get(flags..)?;
        }
    }
    Some(variants)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_dbpf::PackageWriter;
    use oh_formats::types;
    use oh_vfs::GameInstall;
    use std::fs;

    fn words(values: &[u32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    fn current() -> Vec<u8> {
        // Two consecutive variants with the same ID, with no padding after the flag.
        let mut data = words(&[3, 0x123, 1, 3, 2, 2]);
        data.extend([0x34, 0xd8, 0, 0]);
        data.extend(words(&[0x1234_abcd, 0xffff_ffff]));
        data.push(1);
        data.extend(words(&[1]));
        data.extend([0xbb, 0x03]);
        data.extend(words(&[0x1234_abcd, 0]));
        data.push(0);
        data
    }

    #[test]
    fn explicit_ids_order_and_utf16_units_survive_unaligned_records() {
        let presets = decode(&current()).unwrap();
        assert_eq!(presets.len(), 2);
        assert_eq!(presets[0].id, 0x1234_abcd);
        assert_eq!(presets[0].xml, [0xd834, 0]);
        assert_eq!(presets[1].id, 0x1234_abcd);
        assert_eq!(presets[1].xml, [0x03bb]);
    }

    #[test]
    fn old_ids_count_variants_in_other_sections_and_skip_each_flag_array() {
        for version in [1, 2] {
            let mut data = words(&[version, 3, 7, 2, 0, 0]);
            if version == 2 {
                data.extend(words(&[1]));
                data.push(7);
            }
            data.extend(words(&[3, 2, 1]));
            data.extend([0x34, 0x12]);
            data.extend(words(&[0]));
            if version == 2 {
                data.extend(words(&[3]));
                data.extend([8, 9, 10]);
            }
            data.extend(words(&[1, 0]));
            if version == 2 {
                data.extend(words(&[0]));
            }
            let presets = decode(&data).unwrap();
            assert_eq!(presets.len(), 2);
            assert_eq!(presets[0].id, 0x0080_0002);
            assert_eq!(presets[0].xml, [0x1234]);
            assert_eq!(presets[1].id, 0x0080_0003);
            assert!(presets[1].xml.is_empty());
        }
    }

    #[test]
    fn a_repeated_section_replaces_the_previous_contents_only_when_nonempty() {
        let data = words(&[1, 3, 3, 2, 0, 0, 3, 1, 0, 3, 0]);
        let presets = decode(&data).unwrap();
        assert_eq!(presets.len(), 1);
        assert_eq!(presets[0].id, 0x0080_0002);
    }

    #[test]
    fn malformed_resources_do_not_publish_partial_lists() {
        let valid = current();
        for end in 0..valid.len() {
            assert!(decode(&valid[..end]).is_none(), "prefix {end}");
        }
        for bad in [
            words(&[0, 0]),
            words(&[4, 0, 0]),
            words(&[1, 1, 8, 0]),
            words(&[2, 1, 3, 0, u32::MAX]),
            words(&[3, 0, 1, 3, u32::MAX, u32::MAX]),
        ] {
            assert!(decode(&bad).is_none());
        }
    }

    #[test]
    fn group_fallback_only_applies_to_missing_keys() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let game = temp.path().join("game");
        let user = temp.path().join("user");
        fs::create_dir_all(game.join("GameData"))?;
        fs::create_dir_all(&user)?;
        let mut package = PackageWriter::new();
        let key = |group| Tgi {
            type_id: USER_PRESETS,
            group,
            instance: 0x1000_0000_0011,
        };
        let part = |group| Tgi {
            type_id: types::CASP,
            ..key(group)
        };
        package.add(key(0x0800_0012), &current(), true)?;
        package.add(key(0x0800_0013), &current(), false)?;
        package.add(key(0x13), &words(&[3, 0, 0]), false)?;
        package.add(key(0x1800_0014), &current(), false)?;
        package.add(key(0x15), &current(), false)?;
        fs::write(user.join("userPresets.package"), package.finish()?)?;
        let install = GameInstall::discover_with_user_content(&game, Some(&user))?;
        let vfs = Vfs::with_cache(install.sources().to_vec(), &temp.path().join("index"))?;
        let catalog = Catalog::new(&vfs);
        assert_eq!(catalog.for_part(part(0x12)).len(), 2);
        assert_eq!(catalog.for_part(part(0x0800_0012))[0].id, 0x1234_abcd);
        assert!(catalog.for_part(part(0x13)).is_empty());
        assert!(catalog.for_part(part(0x1000_0014)).is_empty());
        assert_eq!(catalog.for_part(part(0x0800_0015)).len(), 2);
        assert!(catalog.for_part(part(0)).is_empty());
        Ok(())
    }
}
