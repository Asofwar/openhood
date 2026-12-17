//! Ordered design lists and a writable profile overlay shared by CAS and products.

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock, RwLock};

use oh_dbpf::Tgi;
use oh_formats::types;
use oh_vfs::{ResourceRef, Vfs};

mod profile;
use profile::Profile;

const USER_PRESETS: u32 = 0x0591_b1af;
const CAS_SECTION: u32 = 3;
const USER_ID: u32 = 0x0080_0000;

#[derive(Clone)]
pub(crate) struct Preset {
    pub(crate) id: u32,
    pub(crate) xml: Vec<u16>,
    pub(crate) content_type: u32,
    pub(crate) subsort: u32,
}

#[derive(Clone, Default)]
struct Designs {
    next: u32,
    sections: [Arc<[Preset]>; 8],
}

impl Designs {
    fn next_id(&mut self) -> u32 {
        let id = USER_ID | (self.next & (USER_ID - 1));
        self.next = self.next.wrapping_add(1);
        id
    }

    fn append(
        &mut self,
        slot: usize,
        xml: Vec<u16>,
        content_type: u8,
        subsort: u32,
    ) -> Option<(u32, u32)> {
        let mut items = self.sections.get(slot)?.to_vec();
        let index = u32::try_from(items.len()).ok()?;
        let id = self.next_id();
        items.push(Preset {
            id,
            xml,
            content_type: content_type.into(),
            subsort,
        });
        self.sections[slot] = items.into();
        Some((id, index))
    }

    fn remove(&mut self, slot: usize, id: u32) -> Option<()> {
        let section = self.sections.get_mut(slot)?;
        let index = section.iter().position(|p| p.id == id)?;
        let mut items = section.to_vec();
        items.remove(index);
        *section = items.into();
        Some(())
    }

    fn encode(&self) -> Option<Vec<u8>> {
        let count = self.sections.iter().filter(|s| !s.is_empty()).count();
        let mut data = Vec::new();
        data.extend(3u32.to_le_bytes());
        data.extend(self.next.to_le_bytes());
        data.extend((count as u32).to_le_bytes());
        for (index, rows) in self
            .sections
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.is_empty())
        {
            data.extend((index as u32).to_le_bytes());
            data.extend(u32::try_from(rows.len()).ok()?.to_le_bytes());
            for preset in rows.iter() {
                data.extend(u32::try_from(preset.xml.len()).ok()?.to_le_bytes());
                data.extend(preset.xml.iter().flat_map(|u| u.to_le_bytes()));
                data.extend(preset.id.to_le_bytes());
                data.extend(preset.subsort.to_le_bytes());
                data.push(u8::try_from(preset.content_type).ok()?);
            }
        }
        Some(data)
    }
}

// None means that the stream is supplied by the mutable profile copy.
#[derive(Default)]
struct Entry {
    resource: Option<ResourceRef>,
    designs: OnceLock<Option<Designs>>,
}

struct Catalog<'a> {
    vfs: &'a Vfs,
    entries: BTreeMap<Tgi, Entry>,
    profile: Option<Profile>,
}

impl<'a> Catalog<'a> {
    fn new(vfs: &'a Vfs, profile: Option<Profile>) -> Self {
        let mut entries: BTreeMap<_, _> = vfs
            .iter_type(USER_PRESETS)
            .map(|resource| {
                (
                    resource.tgi(),
                    Entry {
                        resource: Some(resource),
                        ..Entry::default()
                    },
                )
            })
            .collect();
        if let Some(profile) = &profile {
            for key in profile.keys(USER_PRESETS) {
                if profile.overlay {
                    entries.insert(key, Entry::default());
                } else {
                    entries.entry(key).or_default();
                }
            }
        }
        Self {
            vfs,
            entries,
            profile,
        }
    }

    fn key(&self, part: Tgi) -> Tgi {
        let key = Tgi {
            type_id: USER_PRESETS,
            ..part
        };
        // Only a missing key permits group fallback. New lists use the original group.
        if key.group & 0xf000_0000 == 0 && !self.entries.contains_key(&key) {
            let alternate = Tgi {
                group: key.group ^ 0x0800_0000,
                ..key
            };
            if self.entries.contains_key(&alternate) {
                return alternate;
            }
        }
        key
    }

    fn designs(&self, key: Tgi) -> Option<&Designs> {
        let entry = self.entries.get(&key)?;
        entry
            .designs
            .get_or_init(|| {
                let data = match &entry.resource {
                    Some(resource) => self.vfs.read(resource).ok()?,
                    None => self.profile.as_ref()?.read(key)?,
                };
                parse(&data)
            })
            .as_ref()
    }

    fn for_part(&self, key: Tgi) -> Arc<[Preset]> {
        self.for_section(key, CAS_SECTION)
    }

    fn for_section(&self, key: Tgi, section: u32) -> Arc<[Preset]> {
        self.designs(self.key(key))
            .and_then(|list| list.sections.get(section as usize))
            .cloned()
            .unwrap_or_default()
    }

    fn edit<R>(
        &mut self,
        part: Tgi,
        update: impl FnOnce(&mut Designs, usize) -> Option<R>,
        save: impl FnOnce(&[u8]) -> std::io::Result<()>,
    ) -> Option<R> {
        let slot = section(part.type_id)? as usize;
        let key = self.key(part);
        let mut list = if self.entries.contains_key(&key) {
            self.designs(key)?.clone()
        } else {
            Designs::default()
        };
        let result = update(&mut list, slot)?;
        self.profile
            .as_mut()?
            .change(key, Some(&list.encode()?), save)
            .ok()?;
        self.entries.insert(
            key,
            Entry {
                resource: None,
                designs: OnceLock::from(Some(list)),
            },
        );
        Some(result)
    }
}

fn section(kind: u32) -> Option<u32> {
    if kind == types::CASP {
        Some(CAS_SECTION)
    } else {
        oh_formats::objd::build::preset_section(kind)
    }
}

fn installed() -> Option<&'static RwLock<Catalog<'static>>> {
    static CATALOG: OnceLock<RwLock<Catalog<'static>>> = OnceLock::new();
    let vfs = super::player_vfs().ok()?;
    Some(CATALOG.get_or_init(|| {
        let profile = Profile::open()
            .map_err(|e| eprintln!("Cannot open user presets: {e:#}"))
            .ok();
        RwLock::new(Catalog::new(vfs, profile))
    }))
}

pub(crate) fn for_part(key: Tgi) -> Arc<[Preset]> {
    installed()
        .and_then(|c| c.read().ok())
        .map_or_else(Arc::default, |c| c.for_part(key))
}

pub(crate) fn for_product(key: Tgi) -> Arc<[Preset]> {
    let Some(slot) = section(key.type_id) else {
        return Arc::default();
    };
    installed()
        .and_then(|c| c.read().ok())
        .map_or_else(Arc::default, |c| c.for_section(key, slot))
}

/// Returns the stable ID and the zero-based index within the user section.
pub(crate) fn append(
    key: Tgi,
    xml: Vec<u16>,
    content_type: u8,
    subsort: u32,
) -> Option<(u32, u32)> {
    installed()?.write().ok()?.edit(
        key,
        |list, slot| list.append(slot, xml, content_type, subsort),
        profile::save,
    )
}

pub(crate) fn remove(key: Tgi, id: u32) -> bool {
    installed()
        .and_then(|c| c.write().ok())
        .is_some_and(|mut c| {
            c.edit(key, |list, slot| list.remove(slot, id), profile::save)
                .is_some()
        })
}

pub(crate) fn color_type(ty: u32) -> bool {
    matches!(ty, 0x0632_61da | 0x3a65_af29 | 0x0632_6213 | 0x0632_61f0)
}

pub(crate) fn color(key: Tgi) -> Option<Vec<u8>> {
    if !color_type(key.type_id) {
        return None;
    }
    let c = installed()?.read().ok()?;
    let profile = c.profile.as_ref()?;
    // Before an edit, the mounted VFS already arbitrates the original
    // profile package against higher-priority mods and installed overrides.
    if !profile.overlay && c.vfs.get(&key).is_some() {
        return None;
    }
    profile.read(key).map(|b| b.into_owned())
}

pub(crate) fn has_color(key: Tgi) -> bool {
    color_type(key.type_id)
        && installed()
            .and_then(|c| c.read().ok())
            .is_some_and(|c| c.profile.as_ref().is_some_and(|p| p.contains(key)))
}

fn change_color(key: Tgi, bytes: Option<&[u8]>) -> bool {
    color_type(key.type_id)
        && installed()
            .and_then(|c| c.write().ok())
            .is_some_and(|mut c| {
                c.profile
                    .as_mut()
                    .is_some_and(|p| p.change(key, bytes, profile::save).is_ok())
            })
}

pub(crate) fn put_color(key: Tgi, bytes: Vec<u8>) -> bool {
    change_color(key, Some(&bytes))
}

pub(crate) fn remove_color(key: Tgi) -> bool {
    change_color(key, None)
}

/// Never fall back to a removed stream in the read-only profile package.
pub(crate) fn removed_color(key: Tgi) -> bool {
    color_type(key.type_id)
        && installed().and_then(|c| c.read().ok()).is_some_and(|c| {
            c.profile
                .as_ref()
                .is_some_and(|p| p.overlay && !p.contains(key))
                && c.vfs
                    .get(&key)
                    .and_then(|r| c.vfs.source(&r))
                    .is_some_and(|(_, label)| label.eq_ignore_ascii_case(profile::FILE))
        })
}

pub(super) fn color_keys(ty: u32) -> Vec<Tgi> {
    let Some(c) = installed().and_then(|c| c.read().ok()) else {
        return Vec::new();
    };
    c.profile
        .as_ref()
        .map_or_else(Vec::new, |p| p.keys(ty).collect())
}

fn word(bytes: &mut &[u8]) -> Option<u32> {
    let (value, tail) = bytes.split_first_chunk::<4>()?;
    *bytes = tail;
    Some(u32::from_le_bytes(*value))
}

#[cfg(test)]
fn decode(bytes: &[u8]) -> Option<Vec<Preset>> {
    decode_section(bytes, CAS_SECTION)
}

#[cfg(test)]
fn decode_section(bytes: &[u8], wanted: u32) -> Option<Vec<Preset>> {
    Some(parse(bytes)?.sections.get(wanted as usize)?.to_vec())
}

fn parse(mut bytes: &[u8]) -> Option<Designs> {
    let version = word(&mut bytes)?;
    if !(1..=3).contains(&version) {
        return None;
    }
    let mut list = Designs::default();
    if version == 3 {
        list.next = word(&mut bytes)?;
    }
    for _ in 0..word(&mut bytes)? {
        let section = word(&mut bytes)? as usize;
        if section >= list.sections.len() {
            return None;
        }
        let count = word(&mut bytes)?;
        let mut variants = Vec::new();
        for _ in 0..count {
            let units = word(&mut bytes)? as usize;
            let (text, tail) = bytes.split_at_checked(units.checked_mul(2)?)?;
            bytes = tail;
            let (id, subsort, content_type) = if version == 3 {
                let id = word(&mut bytes)?;
                let subsort = word(&mut bytes)?;
                let (&content, tail) = bytes.split_first()?;
                bytes = tail;
                (id, subsort, u32::from(content))
            } else {
                (list.next_id(), 0, 0)
            };
            let xml = text
                .chunks_exact(2)
                .map(|b| u16::from_le_bytes([b[0], b[1]]))
                .collect();
            variants.push(Preset {
                id,
                xml,
                content_type,
                subsort,
            });
        }
        if version == 2 {
            let flags = word(&mut bytes)? as usize;
            let (values, tail) = bytes.split_at_checked(flags)?;
            for (variant, &value) in variants.iter_mut().zip(values) {
                variant.content_type = u32::from(value);
            }
            bytes = tail;
        }
        if !variants.is_empty() {
            list.sections[section] = variants.into();
        }
    }
    Some(list)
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
        assert_eq!(presets[0].subsort, u32::MAX);
        assert_eq!(presets[0].content_type, 1);
        assert!(decode_section(&current(), 1).unwrap().is_empty());
        assert_eq!(presets[1].id, 0x1234_abcd);
        assert_eq!(presets[1].xml, [0x03bb]);
    }

    #[test]
    fn removal_matches_the_first_explicit_id_even_without_the_ownership_bit() {
        let mut list = parse(&current()).unwrap();
        let slot = CAS_SECTION as usize;
        let id = list.sections[slot][0].id;
        assert_eq!(id & USER_ID, 0);
        assert_eq!(list.remove(slot, id), Some(()));
        assert_eq!(list.sections[slot].len(), 1);
        assert_eq!(list.sections[slot][0].xml, [0x03bb]);
        assert_eq!(list.next, 0x123);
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
            assert_eq!(presets[0].content_type, if version == 2 { 8 } else { 0 });
            assert_eq!(presets[1].content_type, if version == 2 { 9 } else { 0 });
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
        let catalog = Catalog::new(&vfs, None);
        assert_eq!(catalog.for_part(part(0x12)).len(), 2);
        assert_eq!(catalog.for_part(part(0x0800_0012))[0].id, 0x1234_abcd);
        assert!(catalog.for_part(part(0x13)).is_empty());
        assert!(catalog.for_part(part(0x1000_0014)).is_empty());
        assert_eq!(catalog.for_part(part(0x0800_0015)).len(), 2);
        assert!(catalog.for_part(part(0)).is_empty());
        Ok(())
    }

    #[test]
    fn edits_share_ids_and_keep_other_sections_and_a_reader_snapshot() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let vfs = Vfs::with_cache(vec![], &dir.path().join("index"))?;
        let mut c = Catalog::new(&vfs, Some(Profile::default()));
        let part = Tgi {
            type_id: types::CASP,
            group: 2,
            instance: 7,
        };
        let product = Tgi {
            type_id: types::OBJD,
            ..part
        };
        let add = |id| move |list: &mut Designs, slot| list.append(slot, vec![id], 4, 12);
        let mut last = Vec::new();
        let mut save = |bytes: &[u8]| {
            last = bytes.to_vec();
            Ok(())
        };
        assert_eq!(c.edit(part, add(0xd800), &mut save), Some((USER_ID, 0)));
        let before = c.for_part(part);
        assert_eq!(c.edit(product, add(0), &mut save), Some((USER_ID + 1, 0)));
        assert_eq!(c.edit(part, add(11), &mut save), Some((USER_ID + 2, 1)));
        assert_eq!(
            c.edit(part, |d, s| d.remove(s, USER_ID + 1), &mut save),
            None
        );
        assert_eq!(
            c.edit(part, |d, s| d.remove(s, USER_ID), &mut save),
            Some(())
        );
        assert_eq!(before[0].xml, [0xd800]);
        assert_eq!(before.len(), 1);
        let package = oh_dbpf::Package::from_bytes(last)?;
        let mut c = Catalog::new(&vfs, Some(Profile::from_package(package, true)));
        assert_eq!(c.for_part(part)[0].id, USER_ID + 2);
        let product_rows = c.for_section(product, 1);
        assert_eq!(product_rows[0].content_type, 4);
        assert_eq!(product_rows[0].subsort, 12);
        assert_eq!(
            c.edit(part, add(12), |_| Err(
                std::io::ErrorKind::PermissionDenied.into()
            )),
            None
        );
        assert_eq!(c.for_part(part).len(), 1);
        assert_eq!(c.edit(part, add(10), |_| Ok(())), Some((USER_ID + 3, 1)));
        Ok(())
    }

    #[test]
    fn old_sections_upgrade_without_reusing_ids_or_losing_colors() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let vfs = Vfs::with_cache(vec![], &dir.path().join("index"))?;
        let part = Tgi {
            type_id: types::CASP,
            group: 3,
            instance: 7,
        };
        let key = Tgi {
            type_id: USER_PRESETS,
            group: 0x0800_0003,
            ..part
        };
        let color = Tgi {
            type_id: 0x0632_61f0,
            ..part
        };
        let mut profile = Profile::default();
        profile.change(key, Some(&words(&[1, 2, 1, 1, 0, 3, 1, 0])), |_| Ok(()))?;
        profile.change(color, Some(&[1, 2, 0]), |_| Ok(()))?;
        let mut c = Catalog::new(&vfs, Some(profile));
        assert_eq!(
            c.edit(part, |d, s| d.remove(s, USER_ID + 1), |_| Ok(())),
            Some(())
        );
        assert!(c.for_part(part).is_empty());
        assert_eq!(
            c.edit(part, |d, s| d.append(s, vec![], 0, 0), |_| Ok(())),
            Some((USER_ID + 2, 0))
        );
        let profile = c.profile.as_mut().unwrap();
        assert_eq!(&*profile.read(color).unwrap(), &[1, 2, 0]);
        assert_eq!(&profile.read(key).unwrap()[..4], &3u32.to_le_bytes());
        assert!(!profile.contains(Tgi {
            group: part.group,
            ..key
        }));
        profile.change(color, None, |_| Ok(()))?;
        assert!(!profile.contains(color));
        assert_eq!(c.for_part(part)[0].id, USER_ID + 2);
        Ok(())
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_streams_cannot_publish_partial_records(
            data in proptest::collection::vec(proptest::prelude::any::<u8>(), 0..2048)
        ) {
            if let Some(parsed) = parse(&data) {
                let current = parsed.encode().unwrap();
                proptest::prop_assert_eq!(parse(&current).unwrap().encode(), Some(current));
            }
        }
    }
}
