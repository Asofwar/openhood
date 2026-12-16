//! Facial blend resources shared by CAS queries and character assembly.

use std::{
    collections::BTreeMap,
    ffi::c_void,
    ptr::null_mut,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use oh_dbpf::Tgi;
use oh_formats::{
    morphs::{parse_blend, Blend},
    types,
};

use crate::{resource_handle, resources, save_resource_scope};

static BLENDS: Mutex<BTreeMap<u32, Arc<Blend>>> = Mutex::new(BTreeMap::new());

fn handles() -> MutexGuard<'static, BTreeMap<u32, Arc<Blend>>> {
    BLENDS.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn load_key(key: Tgi) -> Option<Arc<Blend>> {
    if !matches!(
        key.type_id,
        types::FACE | types::BLEND_INFO | types::PET_BLEND | types::FUR_BLEND
    ) {
        return None;
    }
    if let Some(blend) =
        save_resource_scope::with_resource(&key, |bytes| Ok(parse_blend(bytes)?)).ok()?
    {
        return Some(Arc::new(blend));
    }
    let vfs = resources::player_vfs().ok()?;
    let bytes = vfs.read(&vfs.get(&key)?).ok()?;
    parse_blend(&bytes).ok().map(Arc::new)
}

pub(crate) fn load(key: [u8; 16]) -> u32 {
    load_key(resources::managed_key(key)).map_or(0, register)
}

fn register(blend: Arc<Blend>) -> u32 {
    let handle = resource_handle::allocate();
    if handle != 0 {
        handles().insert(handle, blend);
    }
    handle
}

fn lookup(handle: u32) -> Option<Arc<Blend>> {
    handles().get(&handle).cloned()
}

pub(crate) fn free(handle: u32) {
    crate::blend_unit::free(handle);
}

pub(crate) fn remove(handle: u32) -> bool {
    handles().remove(&handle).is_some()
}

pub(crate) fn name(handle: u32) -> *mut c_void {
    let Some(blend) = lookup(handle).filter(|blend| !blend.name.is_empty()) else {
        return null_mut();
    };
    resources::task_string(&blend.name, 0).map_or(null_mut(), |text| text.cast())
}

pub(crate) fn blend_type(handle: u32) -> u32 {
    lookup(handle).map_or(0, |blend| blend.blend_type)
}

// A contribution creates a region entry even if its target is empty. Later
// references covered by an earlier entry cannot change the first region or
// the set of supported profiles.
fn entries(blend: &Blend) -> impl Iterator<Item = (u32, u32)> + '_ {
    blend.regions.iter().flat_map(|region| {
        region
            .geometry
            .iter()
            .chain(&region.bones)
            .map(|reference| (region.region, reference.applicability))
    })
}

pub(crate) fn region_flags(handle: u32) -> u32 {
    lookup(handle)
        .and_then(|blend| entries(&blend).next())
        .map_or(0, |(region, _)| region)
}

pub(crate) fn supports(handle: u32, flags: u32) -> bool {
    lookup(handle).is_some_and(|blend| matches_flags(&blend, flags))
}

fn species(flags: u32) -> u32 {
    match flags & 0xcf00 {
        0 => 0x100,
        value => value,
    }
}

pub(crate) fn matches_flags(blend: &Blend, requested: u32) -> bool {
    let wanted = species(requested);
    for (_, flags) in entries(blend) {
        if requested & !flags & 0x307f != 0 {
            continue;
        }
        let available = species(flags);
        // A child entry for either dog size triggers a fresh adult search,
        // retaining the requested size. Only the child pass can restart.
        if requested & 0x7f == 4
            && matches!(wanted, 0x400 | 0x500)
            && matches!(available, 0x400 | 0x500)
        {
            return matches_flags(blend, (requested & !0x7f) | 0x20);
        }
        if wanted == available {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_formats::morphs::{BlendRegion, Reference};

    fn contribution(flags: u32) -> Reference {
        Reference {
            applicability: flags,
            target: None,
            amount: 0.0,
        }
    }

    fn blend(flags: &[u32]) -> Arc<Blend> {
        Arc::new(Blend {
            name: Vec::new(),
            blend_type: 17,
            geometry: None,
            regions: vec![
                BlendRegion {
                    region: 2,
                    geometry: Vec::new(),
                    bones: Vec::new(),
                },
                BlendRegion {
                    region: 0x21,
                    geometry: Vec::new(),
                    bones: flags.iter().copied().map(contribution).collect(),
                },
            ],
        })
    }

    #[test]
    fn each_live_handle_owns_a_reference_until_its_first_free() {
        let mut data = blend(&[0x3420]);
        Arc::get_mut(&mut data).unwrap().regions.push(BlendRegion {
            region: 0x80,
            geometry: vec![contribution(0x1004)],
            bones: Vec::new(),
        });
        let first = register(data.clone());
        let second = register(data);
        assert_ne!(first, second);
        assert_eq!(first >> 24, 0x35);
        assert!(name(first).is_null());
        assert_eq!(blend_type(first), 17);
        assert_eq!(region_flags(first), 0x21);
        assert!(supports(first, 0x420));
        assert!(supports(first, 0x1004));
        free(first);
        free(first);
        assert!(supports(second, 0x420));
        free(second);
        for stale in [0, first, second, first ^ 0xff00_0000] {
            assert!(name(stale).is_null());
            assert_eq!(blend_type(stale), 0);
            assert_eq!(region_flags(stale), 0);
            assert!(!supports(stale, 0x420));
        }
        let empty = register(blend(&[]));
        assert_eq!(region_flags(empty), 0);
        assert!(!supports(empty, 0));
        free(empty);
        assert_eq!(load([0; 16]), 0);
    }

    #[test]
    fn all_requested_age_and_gender_bits_must_match_one_reference() {
        let data = blend(&[0x1024, 0x2104, 0x3420]);
        assert!(matches_flags(&data, 0x1124));
        assert!(matches_flags(&data, 0x2004));
        assert!(matches_flags(&data, 0x8000_0084));
        assert!(!matches_flags(&data, 0x3004));
        assert!(!matches_flags(&data, 0x2008));
        assert!(!matches_flags(&data, 0x520));
        assert!(!matches_flags(&data, 0x4420));
    }

    #[test]
    fn a_matching_canine_child_restarts_the_search_with_adult_age() {
        assert!(!matches_flags(&blend(&[0x3420]), 0x404));
        assert!(!matches_flags(&blend(&[0x3404]), 0x404));
        assert!(matches_flags(&blend(&[0x3420, 0x3504]), 0x1404));
        assert!(matches_flags(&blend(&[0x3404, 0x3520]), 0x2504));
        assert!(!matches_flags(&blend(&[0x3420, 0x1504]), 0x2404));
        assert!(matches_flags(&blend(&[0x3304]), 0x304));
    }

    #[test]
    #[ignore = "requires stock Steam 1.67.2 packages with Pets and an isolated OPENHOOD_BOOT_SCRATCH"]
    fn installed_blends_load_through_the_managed_key_and_release_cleanly() {
        let vfs = resources::player_vfs().unwrap();
        for kind in [
            types::FACE,
            types::BLEND_INFO,
            types::PET_BLEND,
            types::FUR_BLEND,
        ] {
            let mut loaded = 0;
            let mut supported = 0;
            for entry in vfs.iter_type(kind) {
                let key = entry.tgi();
                let mut bytes = [0; 16];
                bytes[..4].copy_from_slice(&key.type_id.to_le_bytes());
                bytes[4..8].copy_from_slice(&key.group.to_le_bytes());
                bytes[8..].copy_from_slice(&key.instance.to_le_bytes());
                let handle = load(bytes);
                if handle == 0 {
                    assert!(vfs.read(&entry).is_err(), "failed to load {key}");
                    continue;
                }
                assert_eq!(handle >> 24, 0x35);
                assert_eq!(blend_type(handle), 2);
                assert!(!lookup(handle).unwrap().name.is_empty());
                supported += usize::from(supports(handle, 0x420));
                free(handle);
                assert!(lookup(handle).is_none());
                loaded += 1;
            }
            assert!(loaded > 0);
            if kind == types::FUR_BLEND {
                assert_eq!((loaded, supported), (30, 15));
            }
            eprintln!("{kind:08X}: {loaded} loaded, {supported} support 0x420");
        }
    }
}
