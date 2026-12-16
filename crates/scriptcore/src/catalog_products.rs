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
const CHECK_PLACEMENT: &str = "UserToolUtils_CheckObjectPlacementImpl";
const WALL_PRODUCT: u32 = 0;
const OBJECT_PRODUCT: u32 = 4;
const CEILING_PRODUCT: u32 = 21;
const PRICE: u32 = 5;
const FIRE_TYPE: u32 = 7;
const INSTANCE_NAME: u32 = 24;
const WALL_PLACEMENT_FLAGS: u32 = 31;
const PET_CANNOT_SIT_UNDER: u32 = 32;
const PETS_CANNOT_JUMP_ON: u32 = 33;
const LARGE_ANIMALS_CANNOT_USE: u32 = 35;
const IS_BUILDABLE_SHELL: u32 = 37;
const IS_GIFTABLE: u32 = 38;
const PRODUCT_TAG: u32 = 0x4500_0000;

/// Keep the words from the winning OBJD. The mounted OBJK index can see
/// a different override for the same key than the base installation.
#[derive(Clone, Copy)]
struct Product {
    key: Tgi,
    flags: objd::Routing,
    fire_type: u32,
    price: f32,
    functions: u32,
}

impl Product {
    fn new(key: Tgi, object: &objd::Object) -> Self {
        Self {
            key,
            flags: object.routing(),
            fire_type: object.fire_type,
            price: object.price,
            functions: object.function_categories,
        }
    }
}

#[derive(Default)]
struct Products {
    sequence: u32,
    live: BTreeMap<u32, Product>,
}

static PRODUCTS: Mutex<Products> = Mutex::new(Products {
    sequence: 0,
    live: BTreeMap::new(),
});

impl Products {
    fn retain(&mut self, product: Product) -> Option<u32> {
        if self.sequence == 0x00ff_ffff {
            return None;
        }
        self.sequence += 1;
        let handle = PRODUCT_TAG | self.sequence;
        self.live.insert(handle, product);
        Some(handle)
    }
}

fn find_product<T>(
    key: Tgi,
    mut registered: impl FnMut(Tgi) -> Result<Option<T>>,
) -> Result<Option<T>> {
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

fn index_object_links(vfs: &Vfs) -> BTreeMap<Tgi, Product> {
    fn catalog_order(key: Tgi) -> (u32, u32, u32, u32) {
        (
            key.instance as u32,
            (key.instance >> 32) as u32,
            key.group,
            key.type_id,
        )
    }

    let mut products: BTreeMap<Tgi, Product> = BTreeMap::new();
    for resource in vfs.iter_type(types::OBJD) {
        let Ok(bytes) = vfs.read(&resource) else {
            continue;
        };
        let Ok(object) = objd::catalog_entry(&bytes) else {
            continue;
        };
        let Some(key) = object.model_link else {
            continue;
        };
        if key.type_id != types::OBJK {
            continue;
        }
        let product = Product::new(resource.tgi(), &object);
        if product.key.group & 0x0100_0000 != 0 && vfs.get(&key).is_none() {
            continue;
        }
        // Native catalog load sorts the keys, then each product replaces the old link.
        products
            .entry(key)
            .and_modify(|current| {
                if catalog_order(current.key) < catalog_order(product.key) {
                    *current = product;
                }
            })
            .or_insert(product);
    }
    products
}

/// The index is synchronous. Individual product bodies remain lazy.
pub(crate) fn loaded() -> bool {
    resources::catalog_index().is_some_and(|index| index.iter_type(types::OBJD).next().is_some())
}

fn refund(available: bool) -> f32 {
    if available {
        0.8
    } else {
        1.
    }
}

/// A catalog can be present before its first product is available.
pub(crate) fn refund_rate() -> f32 {
    refund(resources::catalog_index().is_some())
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
            Ok(Some(Product::new(key, &objd::parse(&data)?)))
        }),
        types::OBJK => resources::player_vfs().and_then(|vfs| {
            static LINKS: OnceLock<BTreeMap<Tgi, Product>> = OnceLock::new();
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

/// Checks the selected catalog product's attachment flags without testing a lot.
pub(crate) fn check_object_placement(handle: u32, surface: u32) -> i8 {
    let Ok(products) = PRODUCTS.lock() else {
        record_unimplemented(CHECK_PLACEMENT);
        return 0;
    };
    let Some(product) = products.live.get(&handle) else {
        return 0;
    };
    i8::from(match surface {
        WALL_PRODUCT => product.flags.wall_placement & 0x4000 != 0,
        CEILING_PRODUCT => product.flags.object_flags & 0x0400 != 0,
        _ => false,
    })
}

/// Each operation writes only its own managed byrefs. The first word is
/// independent of the three product key outputs and the floating-point price.
pub(crate) unsafe fn generic(
    handle: u32,
    operation: u32,
    word: *mut c_void,
    instance: *mut c_void,
    group: *mut c_void,
    type_id: *mut c_void,
    value: *mut c_void,
) -> *mut c_void {
    let Ok(mut products) = PRODUCTS.lock() else {
        record_unimplemented(GENERIC);
        return ptr::null_mut();
    };
    let Some(Product {
        key,
        flags,
        fire_type,
        price,
        functions,
    }) = products.live.get(&handle).copied()
    else {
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
            let price = charged_price(
                price,
                flags.build_categories,
                functions,
                crate::user_tools::price_scales(),
            );
            unsafe { value.cast::<f32>().write_unaligned(price) };
        }
        FIRE_TYPE if !word.is_null() => unsafe { word.cast::<u32>().write_unaligned(fire_type) },
        _ if !word.is_null() => match object_word(operation, flags) {
            Some(bits) => unsafe { word.cast::<u32>().write_unaligned(bits) },
            None => record_unimplemented(GENERIC),
        },
        _ => record_unimplemented(GENERIC),
    }
    ptr::null_mut()
}

fn object_word(operation: u32, flags: objd::Routing) -> Option<u32> {
    Some(match operation {
        WALL_PLACEMENT_FLAGS => flags.wall_placement,
        PET_CANNOT_SIT_UNDER => (flags.secondary_flags >> 2) & 1,
        PETS_CANNOT_JUMP_ON => (flags.secondary_flags >> 3) & 1,
        LARGE_ANIMALS_CANNOT_USE => (flags.secondary_flags >> 4) & 1,
        IS_BUILDABLE_SHELL => (flags.object_flags >> 26) & 1,
        IS_GIFTABLE => (flags.secondary_flags >> 7) & 1,
        _ => return None,
    })
}

/// For an object, any low build bit wins over the buy categories. The
/// separate unrounded construction interface is not an OBJD product.
fn charged_price(
    price: f32,
    build: u32,
    functions: u32,
    scales: Option<crate::user_tools::PriceScales>,
) -> f32 {
    let Some(scales) = scales else { return price };
    let amount = if build & 0x7fff_ffff != 0 {
        price * scales.build
    } else {
        let amount = price * scales.buy;
        if functions & 4 != 0 {
            amount * scales.electronics
        } else {
            amount
        }
    };
    (f64::from(amount) + 0.5).floor() as f32
}

/// The OBJD instance name of a product as a Mono-owned wide string. TS3W
/// copies an empty name for records older than version 0x16.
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
    fn refund_depends_on_the_catalog_and_not_on_open_handles() {
        assert_eq!(refund(false), 1.);
        assert_eq!(refund(true), 0.8);
    }

    #[test]
    fn object_queries_select_one_bit_or_the_whole_wall_mask() {
        for (operation, primary, secondary) in [
            (32, 0, 0x04),
            (33, 0, 0x08),
            (35, 0, 0x10),
            (37, 0x0400_0000, 0),
            (38, 0, 0x80),
        ] {
            let mut flags = objd::Routing {
                object_flags: primary,
                secondary_flags: secondary,
                wall_placement: 0x8123_45af,
                ..Default::default()
            };
            assert_eq!(object_word(operation, flags), Some(1));
            flags.object_flags = !primary;
            flags.secondary_flags = !secondary;
            assert_eq!(object_word(operation, flags), Some(0));
            assert_eq!(object_word(31, flags), Some(0x8123_45af));
        }
        for operation in [34, 36] {
            assert_eq!(object_word(operation, objd::Routing::default()), None);
        }
    }

    #[test]
    fn placement_checks_only_the_requested_surface_on_a_live_product() {
        for (object_flags, wall_placement, wall, ceiling) in [
            (0, 0, 0, 0),
            (0x400, 0, 0, 1),
            (0, 0x4000, 1, 0),
            (0x400, 0x4000, 1, 1),
            (!0x400u32, !0x4000u32, 0, 0),
        ] {
            let product = Product {
                key: Tgi {
                    type_id: types::OBJD,
                    group: 0,
                    instance: 42,
                },
                flags: objd::Routing {
                    object_flags,
                    wall_placement,
                    secondary_flags: u32::MAX,
                    movement_flags: u32::MAX,
                    ..Default::default()
                },
                fire_type: 0,
                price: 0.,
                functions: 0,
            };
            let handle = PRODUCTS.lock().unwrap().retain(product).unwrap();
            assert_eq!(check_object_placement(handle, 21), ceiling);
            assert_eq!(check_object_placement(handle, 0), wall);
            for kind in [1, 4, 22, u32::MAX] {
                assert_eq!(check_object_placement(handle, kind), 0);
            }
            assert_eq!(check_object_placement(handle ^ PRODUCT_TAG, 21), 0);
            PRODUCTS.lock().unwrap().live.remove(&handle);
            assert_eq!(check_object_placement(handle, 21), 0);
            assert_eq!(check_object_placement(handle, 0), 0);
        }
    }

    #[test]
    fn object_price_rounds_after_all_active_scales_and_preserves_missing_manager() {
        let scales = Some(crate::user_tools::PriceScales {
            build: 2.,
            buy: 0.5,
            electronics: 3.,
        });
        assert_eq!(charged_price(10.5, 0, 4, None), 10.5);
        assert_eq!(charged_price(10.5, 1, 4, scales), 21.);
        assert_eq!(charged_price(10.5, 0, 4, scales), 16.);
        assert_eq!(charged_price(10.5, 0x8000_0000, 0, scales), 5.);
        assert_eq!(charged_price(-5., 0, 0, scales), -2.);
        assert_eq!(charged_price(12.5, 0, 0, Some(Default::default())), 13.);
        assert_eq!(
            charged_price(0.49999997, 0, 0, Some(Default::default())),
            0.
        );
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
                Ok(None::<Tgi>)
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
            let product = Product {
                key,
                flags: objd::Routing::default(),
                fire_type: 0,
                price: 0.,
                functions: 0,
            };
            (
                products.retain(product).unwrap(),
                products.retain(product).unwrap(),
            )
        };
        assert_ne!(first, second);
        assert_eq!(first >> 24, 0x45);
        let mut id = 0u64;
        let mut group = 1u32;
        let mut kind = 0u32;
        let mut word = 0xdead_beefu32;
        unsafe {
            generic(
                first,
                4,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            );
            generic(
                first,
                38,
                ptr::from_mut(&mut word).cast(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            );
            generic(
                second,
                0,
                ptr::from_mut(&mut word).cast(),
                ptr::from_mut(&mut id).cast(),
                ptr::from_mut(&mut group).cast(),
                ptr::from_mut(&mut kind).cast(),
                ptr::null_mut(),
            );
            assert_eq!(word, 0xdead_beef);
            generic(
                second,
                38,
                ptr::from_mut(&mut word).cast(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            );
            generic(
                second,
                4,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            );
        }
        assert_eq!(word, 0);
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
            let mut body = vec![0; 4 + 1];
            body.extend(12u32.to_le_bytes()); // Common product version.
            body.extend([0; 16 + 2 + 4 + 8 + 1 + 8 + 1]);
            body.extend(2.5f32.to_le_bytes()); // Environment score.
            let fire_type = if product == catalog {
                0x8123_4567u32
            } else {
                0
            };
            body.extend(fire_type.to_le_bytes());
            body.extend([0; 2 + 4]);
            body.extend(model_index.to_le_bytes());
            body.extend(0u32.to_le_bytes());
            body.extend(if product == catalog { 0x80u32 } else { 0 }.to_le_bytes());
            body.extend([0; 16 + 1 + 9 + 8 + 24 + 4]);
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
        let product = index_object_links(&vfs)[&objk];
        assert_eq!(product.key, catalog);
        let handle = PRODUCTS.lock().unwrap().retain(product).unwrap();
        let mut word = u32::MAX;
        let mut id = 100u64;
        let mut group = 200u32;
        let mut kind = 300u32;
        let mut price = 400f32;
        for (operation, expected) in [(7, 0x8123_4567), (38, 1)] {
            let result = unsafe {
                generic(
                    handle,
                    operation,
                    ptr::from_mut(&mut word).cast(),
                    ptr::from_mut(&mut id).cast(),
                    ptr::from_mut(&mut group).cast(),
                    ptr::from_mut(&mut kind).cast(),
                    ptr::from_mut(&mut price).cast(),
                )
            };
            assert!(result.is_null());
            assert_eq!(word, expected);
            assert_eq!((id, group, kind, price), (100, 200, 300, 400.0));
        }
        PRODUCTS.lock().unwrap().live.remove(&handle);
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
            products.live.remove(&handle).map(|product| product.key),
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
