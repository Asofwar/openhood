//! Object catalog handles held by the original managed BuildBuyProduct.

use std::{
    collections::BTreeMap,
    ffi::c_void,
    ptr,
    sync::{Mutex, OnceLock},
};

use anyhow::Result;
use oh_dbpf::Tgi;
use oh_formats::{objd, types};
use oh_vfs::Vfs;

use crate::{resources, saved_native_reader::record_unimplemented};

const GET: &str = "UserToolUtils_GetProductImpl";
const GENERIC: &str = "UserToolUtils_ProductGenericImpl";
const OBJECT_PRODUCT: u32 = 4;
/// Writes the price the build/buy tools charge (`0xCE9AFC`).
const PRICE: u32 = 5;
/// Returns the catalog instance name (`0xCEA2DE`).
const INSTANCE_NAME: u32 = 24;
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

fn find_product(
    key: Tgi,
    mut registered: impl FnMut(Tgi) -> Result<Option<Tgi>>,
) -> Result<Option<Tgi>> {
    if let Some(product) = registered(key)? {
        return Ok(Some(product));
    }
    if key.group & 0xf000_0000 == 0 {
        let alternate = Tgi {
            group: key.group ^ 0x0800_0000,
            ..key
        };
        return registered(alternate);
    }
    Ok(None)
}

fn index_object_links(vfs: &Vfs) -> BTreeMap<Tgi, Tgi> {
    fn catalog_order(key: Tgi) -> (u32, u32, u32, u32) {
        (
            key.instance as u32,
            (key.instance >> 32) as u32,
            key.group,
            key.type_id,
        )
    }

    let mut products: BTreeMap<Tgi, Tgi> = BTreeMap::new();
    for resource in vfs.iter_type(types::OBJD) {
        let Ok(bytes) = vfs.read(&resource) else {
            continue;
        };
        let Ok(Some(key)) = objd::model_link(&bytes) else {
            continue;
        };
        if key.type_id != types::OBJK {
            continue;
        }
        let catalog_key = resource.tgi();
        if catalog_key.group & 0x0100_0000 != 0 && vfs.get(&key).is_none() {
            continue;
        }
        // Native catalog load sorts the keys, then each product replaces the old link.
        products
            .entry(key)
            .and_modify(|current| {
                if catalog_order(*current) < catalog_order(catalog_key) {
                    *current = catalog_key;
                }
            })
            .or_insert(catalog_key);
    }
    products
}

pub(crate) fn get(category: u32, instance: u64, group: u32, type_id: u32) -> u32 {
    if category != OBJECT_PRODUCT {
        record_unimplemented(GET);
        return 0;
    }
    let key = Tgi {
        type_id,
        group,
        instance,
    };
    let result = match type_id {
        types::OBJD => find_product(key, |key| {
            let Some(data) = resources::find_installed_resource(key)? else {
                return Ok(None);
            };
            objd::parse(&data)?;
            Ok(Some(key))
        }),
        types::OBJK => resources::player_vfs().and_then(|vfs| {
            static LINKS: OnceLock<BTreeMap<Tgi, Tgi>> = OnceLock::new();
            let links = LINKS.get_or_init(|| index_object_links(vfs));
            find_product(key, |key| Ok(links.get(&key).copied()))
        }),
        _ => return 0,
    };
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
    value: *mut c_void,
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
        INSTANCE_NAME => {
            drop(products);
            return instance_name(key).unwrap_or_else(|| {
                record_unimplemented(GENERIC);
                ptr::null_mut()
            });
        }
        PRICE if !value.is_null() => {
            drop(products);
            match catalog_price(key).and_then(charged_price) {
                Some(price) => unsafe { value.cast::<f32>().write_unaligned(price) },
                None => record_unimplemented(GENERIC),
            }
        }
        _ => record_unimplemented(GENERIC),
    }
    ptr::null_mut()
}

fn catalog_price(key: Tgi) -> Option<f32> {
    if key.type_id != types::OBJD {
        return None;
    }
    let data = resources::find_installed_resource(key).ok()??;
    objd::parse(&data).ok().map(|object| object.price)
}

/// The price `0xCEF760` charges for a catalog price.
///
/// It scales the price (`+0x58`) by one of the user tool manager's
/// multipliers (`+0x16C`, `+0x170`, `+0x174`, each 1.0 from `0xCF1800`) and
/// rounds with `floor(p + 0.5)` except for build products that answer
/// interface `0x4ED4893`. OpenHood keeps every multiplier at 1.0, so a
/// whole price is charged unchanged on every branch; a fractional price
/// would depend on the branch and stays unresolved.
fn charged_price(price: f32) -> Option<f32> {
    (price.fract() == 0.0).then_some(price)
}

/// The OBJD instance name of a product as a Mono-owned wide string. TS3W
/// copies an empty name for records older than version 0x16 (`0xC989D5`).
fn instance_name(key: Tgi) -> Option<*mut c_void> {
    if key.type_id != types::OBJD {
        return None;
    }
    let data = resources::find_installed_resource(key).ok()??;
    let object = objd::parse(&data).ok()?;
    let units: Vec<u16> = object.instance_name.encode_utf16().collect();
    resources::task_string(&units, 0u16).ok().map(|p| p.cast())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_whole_catalog_price_is_charged_unchanged() {
        assert_eq!(charged_price(1500.0), Some(1500.0));
        assert_eq!(charged_price(0.0), Some(0.0));
        assert_eq!(charged_price(12.5), None);
    }

    #[test]
    fn lookup_checks_the_exact_group_before_its_native_alternate() -> Result<()> {
        let key = Tgi {
            type_id: types::OBJD,
            group: 0,
            instance: 1234,
        };
        let mut seen = Vec::new();
        let found = find_product(key, |candidate| {
            seen.push(candidate);
            Ok((candidate.group != 0).then_some(candidate))
        })?
        .unwrap();
        assert_eq!(found.group, 0x0800_0000);
        assert_eq!(seen, [key, found]);
        assert_eq!(find_product(key, |_| Ok(Some(key)))?, Some(key));
        let reserved = Tgi {
            group: 0xf000_0000,
            ..key
        };
        assert_eq!(
            find_product(reserved, |candidate| {
                assert_eq!(candidate, reserved);
                Ok(None)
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
            generic(
                first,
                4,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            );
            generic(
                second,
                0,
                ptr::from_mut(&mut id).cast(),
                ptr::from_mut(&mut group).cast(),
                ptr::from_mut(&mut kind).cast(),
                ptr::null_mut(),
            );
            generic(
                second,
                4,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            );
        }
        assert_eq!((id, group, kind), (key.instance, key.group, key.type_id));
        assert!(!PRODUCTS.lock().unwrap().live.contains_key(&first));
    }

    #[test]
    fn object_link_uses_the_referenced_catalog_record() -> Result<()> {
        let objk = Tgi {
            type_id: types::OBJK,
            group: 0,
            instance: 5,
        };
        let decoy = Tgi {
            type_id: types::OBJD,
            ..objk
        };
        let catalog = Tgi {
            group: 0x0800_0000,
            instance: 24,
            ..decoy
        };
        let earlier_catalog = Tgi {
            instance: 0x1_0000_0001,
            ..catalog
        };
        let missing_required_model = Tgi {
            group: 0x0100_0000,
            instance: 30,
            ..catalog
        };
        let mut package = oh_dbpf::PackageWriter::new();
        for (product, model_index) in [
            (decoy, u32::MAX),
            (catalog, 0),
            (earlier_catalog, 0),
            (missing_required_model, 0),
        ] {
            let mut body = vec![0; 4 + 1 + 4 + 16 + 2 + 4 + 8 + 1 + 23];
            body.extend(model_index.to_le_bytes());
            body.extend([0; 24 + 1 + 9 + 8 + 24 + 4]);
            let mut record = 0x21u32.to_le_bytes().to_vec();
            record.extend(u32::try_from(4 + body.len())?.to_le_bytes());
            record.extend(20u32.to_le_bytes());
            record.extend(body);
            record.extend(1u32.to_le_bytes());
            record.extend(objk.type_id.to_le_bytes());
            record.extend(objk.group.to_le_bytes());
            record.extend(objk.instance.to_le_bytes());
            package.add(product, &record, false)?;
        }
        package.add(
            Tgi {
                instance: 32,
                ..catalog
            },
            b"truncated",
            false,
        )?;
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("catalog.package");
        std::fs::write(&path, package.finish()?)?;
        let vfs = Vfs::with_cache(
            vec![oh_vfs::Source::new(path, 0)],
            &temp.path().join("index"),
        )?;
        assert_eq!(index_object_links(&vfs).get(&objk), Some(&catalog));
        Ok(())
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR and the original object catalog"]
    fn saved_insect_spawner_resolves_its_catalog_product_by_objk() -> Result<()> {
        let key = Tgi {
            type_id: types::OBJK,
            group: 0,
            instance: 0xD10,
        };
        let vfs = resources::player_vfs()?;
        let Some(resource) = vfs.get(&key) else {
            anyhow::bail!("InsectSpawner5 script key absent");
        };
        assert!(objd::parse_objk_script_class(&vfs.read(&resource)?)?
            .is_some_and(|class| class.ends_with(".InsectSpawner5")));
        let handle = get(OBJECT_PRODUCT, key.instance, key.group, key.type_id);
        assert_eq!(handle >> 24, 0x45);
        let mut products = PRODUCTS.lock().unwrap();
        assert_eq!(
            products.live.remove(&handle),
            Some(Tgi {
                type_id: types::OBJD,
                ..key
            })
        );
        Ok(())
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
            find_product(key, |candidate| {
                let Some(resource) = vfs.get(&candidate) else {
                    return Ok(None);
                };
                objd::parse(&vfs.read(&resource)?)?;
                Ok(Some(candidate))
            })?,
            Some(key)
        );
        Ok(())
    }
}
