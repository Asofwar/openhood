//! Object catalog handles held by the original managed BuildBuyProduct.

use std::{collections::BTreeMap, ffi::c_void, ptr, sync::Mutex};

use anyhow::Result;
use oh_dbpf::Tgi;
use oh_formats::{objd, types};

use crate::{resources, saved_native_reader::record_unimplemented};

const GET: &str = "UserToolUtils_GetProductImpl";
const GENERIC: &str = "UserToolUtils_ProductGenericImpl";
const OBJECT_PRODUCT: u32 = 4;
const PRODUCT_TAG: u32 = 0x4500_0000;

#[derive(Default)]
struct Products {
    sequence: u32,
    live: BTreeMap<u32, Tgi>,
}

static PRODUCTS: Mutex<Products> = Mutex::new(Products {
    sequence: 0,
    live: BTreeMap::new(),
});

impl Products {
    fn retain(&mut self, key: Tgi) -> Option<u32> {
        if self.sequence == 0x00ff_ffff {
            return None;
        }
        self.sequence += 1;
        let handle = PRODUCT_TAG | self.sequence;
        self.live.insert(handle, key);
        Some(handle)
    }
}

fn find_objd(key: Tgi, mut registered: impl FnMut(Tgi) -> Result<bool>) -> Result<Option<Tgi>> {
    if registered(key)? {
        return Ok(Some(key));
    }
    if key.group & 0xf000_0000 == 0 {
        let alternate = Tgi {
            group: key.group ^ 0x0800_0000,
            ..key
        };
        if registered(alternate)? {
            return Ok(Some(alternate));
        }
    }
    Ok(None)
}

pub(crate) fn get(category: u32, instance: u64, group: u32, type_id: u32) -> u32 {
    if category != OBJECT_PRODUCT || type_id == types::OBJK {
        record_unimplemented(GET);
        return 0;
    }
    if type_id != types::OBJD {
        return 0;
    }
    let key = Tgi {
        type_id,
        group,
        instance,
    };
    let result = find_objd(key, |key| {
        let Some(data) = resources::find_installed_resource(key)? else {
            return Ok(false);
        };
        objd::parse(&data)?;
        Ok(true)
    });
    match result {
        Ok(None) => 0,
        Ok(Some(found)) => PRODUCTS
            .lock()
            .ok()
            .and_then(|mut items| items.retain(found))
            .unwrap_or_else(|| {
                record_unimplemented(GET);
                0
            }),
        Err(_) => {
            record_unimplemented(GET);
            0
        }
    }
}

/// The three key outputs are writable managed byrefs for operation zero.
pub(crate) unsafe fn generic(
    handle: u32,
    operation: u32,
    instance: *mut c_void,
    group: *mut c_void,
    type_id: *mut c_void,
) -> *mut c_void {
    let Ok(mut products) = PRODUCTS.lock() else {
        record_unimplemented(GENERIC);
        return ptr::null_mut();
    };
    let Some(key) = products.live.get(&handle).copied() else {
        return ptr::null_mut();
    };
    match operation {
        0 if !instance.is_null() && !group.is_null() && !type_id.is_null() => unsafe {
            instance.cast::<u64>().write_unaligned(key.instance);
            group.cast::<u32>().write_unaligned(key.group);
            type_id.cast::<u32>().write_unaligned(key.type_id);
        },
        4 => {
            products.live.remove(&handle);
        }
        _ => record_unimplemented(GENERIC),
    }
    ptr::null_mut()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_checks_the_exact_group_before_its_native_alternate() -> Result<()> {
        let key = Tgi {
            type_id: types::OBJD,
            group: 0,
            instance: 1234,
        };
        let mut seen = Vec::new();
        let found = find_objd(key, |candidate| {
            seen.push(candidate);
            Ok(candidate.group != 0)
        })?
        .unwrap();
        assert_eq!(found.group, 0x0800_0000);
        assert_eq!(seen, [key, found]);
        assert_eq!(find_objd(key, |_| Ok(true))?, Some(key));
        let reserved = Tgi {
            group: 0xf000_0000,
            ..key
        };
        assert_eq!(
            find_objd(reserved, |candidate| {
                assert_eq!(candidate, reserved);
                Ok(false)
            })?,
            None
        );
        Ok(())
    }

    #[test]
    fn independent_product_references_survive_release_of_another_handle() {
        let key = Tgi {
            type_id: types::OBJD,
            group: 0,
            instance: 1234,
        };
        let (first, second) = {
            let mut products = PRODUCTS.lock().unwrap();
            (products.retain(key).unwrap(), products.retain(key).unwrap())
        };
        assert_ne!(first, second);
        assert_eq!(first >> 24, 0x45);
        let mut id = 0u64;
        let mut group = 1u32;
        let mut kind = 0u32;
        unsafe {
            generic(first, 4, ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
            generic(
                second,
                0,
                ptr::from_mut(&mut id).cast(),
                ptr::from_mut(&mut group).cast(),
                ptr::from_mut(&mut kind).cast(),
            );
            generic(second, 4, ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
        }
        assert_eq!((id, group, kind), (key.instance, key.group, key.type_id));
        assert!(!PRODUCTS.lock().unwrap().live.contains_key(&first));
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR with the installed object catalog"]
    fn saved_country_window_has_an_installed_product() -> Result<()> {
        let root = std::path::PathBuf::from(std::env::var("OPENHOOD_GAME_DIR")?);
        let game = oh_vfs::GameInstall::discover(&root)?;
        let vfs = oh_vfs::Vfs::new(game.sources().to_vec())?;
        let key = Tgi {
            type_id: types::OBJD,
            group: 0,
            instance: 1048,
        };
        assert_eq!(
            find_objd(key, |candidate| {
                let Some(resource) = vfs.get(&candidate) else {
                    return Ok(false);
                };
                objd::parse(&vfs.read(&resource)?)?;
                Ok(true)
            })?,
            Some(key)
        );
        Ok(())
    }
}
