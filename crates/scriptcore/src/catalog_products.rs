//! Object catalog handles held by the original managed BuildBuyProduct.

use std::{
    borrow::Cow,
    collections::BTreeMap,
    ffi::c_void,
    ptr,
    sync::{Arc, Mutex, OnceLock},
};

use anyhow::Result;
use oh_dbpf::Tgi;
use oh_formats::{objd, types};
use oh_vfs::Vfs;

use crate::{resources, saved_native_reader::record_unimplemented};

pub(crate) mod design_presets;
pub(crate) mod lists;
pub(crate) mod modular;
pub(crate) mod moodlets;
#[cfg(all(test, native_stubs))]
mod player_content;
pub(crate) mod presets;

const GET: &str = "UserToolUtils_GetProductImpl";
const GENERIC: &str = "UserToolUtils_ProductGenericImpl";
const CHECK_PLACEMENT: &str = "UserToolUtils_CheckObjectPlacementImpl";
const WALL_PRODUCT: u32 = 0;
const OBJECT_PRODUCT: u32 = 4;
const CEILING_PRODUCT: u32 = 21;
const PRICE: u32 = 5;
const FIRE_TYPE: u32 = 7;
const MODEL_KEY: u32 = 23;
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
#[derive(Clone)]
struct Product {
    key: Tgi,
    object: Arc<objd::Object>,
}

/// An empty native category has a dedicated high bit. Retain the original
/// fields in the format reader for consumers that need the on-disk flags.
fn normalize_categories(object: &mut objd::Object) {
    const EMPTY: u32 = 1 << 31;
    for value in [
        &mut object.room_categories,
        &mut object.function_categories,
        &mut object.build_categories,
    ] {
        if *value == 0 {
            *value = EMPTY;
        }
    }
    for value in [
        &mut object.first_subcategories,
        &mut object.second_subcategories,
        &mut object.placement_masks,
    ] {
        if *value == 0 {
            *value = 1 << 63;
        }
    }
    if object.build_categories == EMPTY {
        object.build_categories |= build_categories(object.object_flags);
    }
}

/// The build categories TS3W derives from the object flags of a record
/// without any.
pub(crate) fn build_categories(object_flags: u32) -> u32 {
    [
        (3, 1),
        (4, 2),
        (5, 3),
        (7, 5),
        (11, 6),
        (12, 7),
        (13, 9),
        (14, 4),
    ]
    .into_iter()
    .filter(|&(source, _)| object_flags & (1 << source) != 0)
    .fold(0, |categories, (_, target)| categories | 1 << target)
}

/// Whether the game keeps an object in the scene while its lot has only the
/// distance model. It asks no other question, such as size or distance.
#[cfg(native_stubs)]
pub(crate) fn stays_with_distance_model(object: &objd::Object) -> bool {
    /// Bit 7 is a rabbit hole. What the other two stand for is unknown.
    const KEPT: u32 = 1 << 7 | 1 << 18 | 1 << 31;
    /// The build categories flower, shrub and tree.
    const PLANTS: u32 = 0xE00;
    object.object_flags & KEPT != 0 || object.build_categories & PLANTS != 0
}

impl Product {
    fn new(key: Tgi, mut object: objd::Object) -> Self {
        if key.type_id == types::OBJD {
            normalize_categories(&mut object);
        }
        Self {
            key,
            object: Arc::new(object),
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
    fn next_handle(&mut self) -> Option<u32> {
        if self.sequence == 0x00ff_ffff {
            return None;
        }
        self.sequence += 1;
        Some(PRODUCT_TAG | self.sequence)
    }

    fn retain(&mut self, product: Product) -> Option<u32> {
        let handle = self.next_handle()?;
        self.live.insert(handle, product);
        Some(handle)
    }
}

/// Design swaps and catalog products share a tag, but own different payloads.
pub(crate) fn next_design_handle() -> Option<u32> {
    PRODUCTS.lock().ok()?.next_handle()
}

pub(crate) fn design_product(key: Tgi) -> Option<Tgi> {
    resolve(key).ok().flatten().map(|product| product.key)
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
        let product = Product::new(resource.tgi(), object);
        if product.key.group & 0x0100_0000 != 0 && vfs.get(&key).is_none() {
            continue;
        }
        // Native catalog load sorts the keys, then each product replaces the old link.
        products
            .entry(key)
            .and_modify(|current| {
                if lists::key_order(current.key) < lists::key_order(product.key) {
                    *current = product.clone();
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

/// The catalog of the game asks for each key once and leaves out a record that
/// cannot be read, without a look at the packages below. The key then has no
/// product, and a query goes on to the paired key.
fn record(
    key: Tgi,
    stored: Result<Option<Cow<'_, [u8]>>>,
    exists: impl FnOnce(Tgi) -> bool,
) -> Option<Product> {
    let parsed = stored.and_then(|data| {
        let object = data.map(|data| objd::catalog_entry(&data)).transpose()?;
        Ok(object.map(|object| Product::new(key, object)))
    });
    let product = parsed.unwrap_or_else(|error| {
        // The patches remove records on purpose.
        let removed = matches!(
            error.downcast_ref::<oh_dbpf::DbpfError>(),
            Some(oh_dbpf::DbpfError::NoResourceStream(_))
        );
        if !removed {
            oh_vfs::log_once(format!(
                "CATALOG_RECORD_UNREADABLE key={key} error={error:#}"
            ));
        }
        None
    });
    // A record of custom content needs its model, under the exact key.
    product.filter(|product| {
        key.group & 0x0100_0000 == 0 || product.object.model_link.is_some_and(exists)
    })
}

/// The product of a record under exactly this key.
fn installed_product(vfs: &Vfs, key: Tgi) -> Option<Product> {
    let stored = vfs.get(&key).map(|row| vfs.read(&row)).transpose();
    record(key, stored, |model| vfs.get(&model).is_some())
}

fn resolve(key: Tgi) -> Result<Option<Product>> {
    match key.type_id {
        types::OBJD => {
            // Only a missing mount is an error; a record fails for itself.
            anyhow::ensure!(resources::catalog_index().is_some(), "no catalog");
            let vfs = resources::player_vfs()?;
            find_product(key, |key| {
                #[cfg(native_stubs)]
                if let Some(bytes) = crate::download_content::install::resource(key) {
                    let exists = |model| vfs.get(&model).is_some();
                    return Ok(record(key, Ok(Some(Cow::Owned(bytes))), exists));
                }
                Ok(installed_product(vfs, key))
            })
        }
        types::OBJK => resources::player_vfs().and_then(|vfs| {
            static LINKS: OnceLock<BTreeMap<Tgi, Product>> = OnceLock::new();
            let links = LINKS.get_or_init(|| index_object_links(vfs));
            find_product(key, |key| Ok(links.get(&key).cloned()))
        }),
        _ => Ok(None),
    }
}

/// Query a product by either catalog key, without retaining a managed handle.
pub(crate) fn object_entry(key: Tgi) -> Option<Arc<objd::Object>> {
    try_object_entry(key).ok().flatten()
}

/// [`object_entry`] that tells a failed read apart from a missing product.
pub(crate) fn try_object_entry(key: Tgi) -> Result<Option<Arc<objd::Object>>> {
    Ok(resolve(key)?.map(|entry| entry.object))
}

pub(crate) fn get(category: u32, instance: u64, group: u32, type_id: u32) -> u32 {
    let key = Tgi {
        type_id,
        group,
        instance,
    };
    let result = match category {
        1 => Ok(lists::surface_key(2, key)),
        2 => Ok(lists::surface_key(1, key)),
        25 => Ok(lists::surface_key(4, key)),
        OBJECT_PRODUCT | 20 => resolve(key),
        _ => Ok(lists::lookup(category, key)),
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
        WALL_PRODUCT => product.object.wall_placement & 0x4000 != 0,
        CEILING_PRODUCT => product.object.object_flags & 0x0400 != 0,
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
    let Some(Product { key, object }) = products.live.get(&handle).cloned() else {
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
        10..=14 | INSTANCE_NAME | 31 | 34 | 36 if key.type_id != types::OBJD => {}
        15 | 16 if object.finish.is_some() && !word.is_null() => {
            if let Some(finish) = &object.finish {
                unsafe {
                    word.cast::<u32>().write_unaligned(if operation == 15 {
                        finish.kind
                    } else {
                        finish.category
                    })
                };
            }
        }
        29 if key.type_id != types::OBJD && !word.is_null() => unsafe {
            word.cast::<u32>().write_unaligned(1)
        },
        1 | 2 | INSTANCE_NAME => {
            drop(products);
            return product_text(&object, operation).unwrap_or_else(|| {
                record_unimplemented(GENERIC);
                ptr::null_mut()
            });
        }
        PRICE if !value.is_null() => {
            drop(products);
            let price = shown_price(key, &object);
            unsafe { value.cast::<f32>().write_unaligned(price) };
        }
        6 if !value.is_null() => unsafe {
            value
                .cast::<f32>()
                .write_unaligned(object.environment_score)
        },
        17..=22 if !word.is_null() => {
            drop(products);
            let input = if operation >= 19 {
                unsafe { word.cast::<u32>().read_unaligned() }
            } else {
                0
            };
            let answer = presets::List::new(key, &object).query(operation, input);
            unsafe { word.cast::<u32>().write_unaligned(answer) };
        }
        13 | 14 | 36 | 39 if !instance.is_null() => {
            let mask = match operation {
                13 => object.first_subcategories,
                14 => object.placement_masks,
                36 => object.second_subcategories,
                _ => object.name_key,
            };
            unsafe { instance.cast::<u64>().write_unaligned(mask) };
        }
        MODEL_KEY if key.type_id != types::OBJD => {}
        MODEL_KEY
            if [word, instance, group, type_id]
                .iter()
                .all(|p| !p.is_null()) =>
        {
            drop(products);
            let model = match model_key(&object) {
                Ok(model) => model,
                Err(error) => {
                    eprintln!("{GENERIC}: model of product {key}: {error:#}");
                    record_unimplemented(GENERIC);
                    return ptr::null_mut();
                }
            };
            // Without a model the caller keeps its key.
            unsafe {
                word.cast::<u32>()
                    .write_unaligned(u32::from(model.is_some()))
            };
            if let Some(model) = model {
                unsafe {
                    instance.cast::<u64>().write_unaligned(model.instance);
                    group.cast::<u32>().write_unaligned(model.group);
                    type_id.cast::<u32>().write_unaligned(model.type_id);
                }
            }
        }
        // Pattern-only getters leave output arguments intact on objects.
        15 | 16 => {}
        25 | 27 if !word.is_null() => {
            let bits = match (key.type_id, operation, object.build) {
                (objd::build::PAINT, 25, Some(f)) => f.subcategory,
                (types::ROOF_STYLE, 27, Some(f)) => u32::from((18..=29).contains(&f.kind)),
                _ => 0,
            };
            unsafe { word.cast::<u32>().write_unaligned(bits) };
        }
        _ if !word.is_null() => match product_word(operation, &object) {
            Some(bits) => unsafe { word.cast::<u32>().write_unaligned(bits) },
            None => record_unimplemented(GENERIC),
        },
        _ => record_unimplemented(GENERIC),
    }
    ptr::null_mut()
}

/// The model that the product's script object (OBJK) names.
fn model_key(object: &objd::Object) -> Result<Option<Tgi>> {
    let Some(link) = object.model_link else {
        return Ok(None);
    };
    let Some(bytes) = crate::object_factory::saved_or_catalog(link)? else {
        return Ok(None);
    };
    Ok(objd::parse_objk(&bytes)?)
}

fn product_word(operation: u32, object: &objd::Object) -> Option<u32> {
    Some(match operation {
        3 => u32::from(object.catalog_status),
        FIRE_TYPE => object.fire_type,
        8 => u32::from(object.stealable),
        9 => u32::from(object.repossessable),
        10 => object.room_categories,
        11 => object.function_categories,
        12 => object.build_categories,

        28 => object.product_set,
        29 => object.levels,
        30 => u32::from(object.visible_in_world_builder),
        _ => return object_word(operation, object.routing()),
    })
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

/// The price that the catalog shows and the tools charge.
fn shown_price(key: Tgi, object: &objd::Object) -> f32 {
    let scales = crate::user_tools::price_scales();
    if matches!(
        key.type_id,
        objd::build::WATER | objd::build::SCULPT | objd::build::PAINT
    ) {
        return scales.map_or(object.price, |s| object.price * s.build);
    }
    let build = if key.type_id == types::OBJD {
        object.routing().build_categories
    } else {
        1
    };
    charged_price(object.price, build, object.function_categories, scales)
}

/// What the tools charge for an object or for one unit of a building product.
/// An object that is not in the catalog costs nothing.
pub(crate) fn object_price(key: Tgi) -> Option<f32> {
    let product = match key.type_id {
        types::OBJD | types::OBJK => match resolve(key).ok()? {
            Some(product) => product,
            None => return Some(0.),
        },
        _ => lists::building_product(key)?,
    };
    Some(shown_price(product.key, &product.object))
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

/// The empty FNV seed selects the embedded string. A missing translation
/// for a real key leaves the variant's initially empty string unchanged.
fn product_text(object: &objd::Object, operation: u32) -> Option<*mut c_void> {
    let units = if operation == INSTANCE_NAME {
        object.instance_name.encode_utf16().collect::<Vec<_>>()
    } else {
        let id = if operation == 1 {
            object.name_key
        } else {
            object.description_key
        };
        if id == 0xcbf2_9ce4_8422_2325 {
            if operation == 1 {
                object.internal_name.encode_utf16().collect()
            } else {
                object.description.clone()
            }
        } else {
            crate::saved_native_reader::component_queries::localized(id)?
                .unwrap_or_default()
                .encode_utf16()
                .collect()
        }
    };
    resources::task_string(&units, 0u16).ok().map(|p| p.cast())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absent_categories_use_a_dedicated_bit_before_inference() {
        let mut object = objd::Object {
            object_flags: (1 << 3) | (1 << 14),
            ..Default::default()
        };
        normalize_categories(&mut object);
        assert_eq!(object.build_categories, 0x8000_0012);
        assert_eq!(object.function_categories, 1 << 31);
        assert_eq!(object.second_subcategories, 1 << 63);
        object.build_categories = 0x40;
        normalize_categories(&mut object);
        assert_eq!(object.build_categories, 0x40);
    }

    #[test]
    #[cfg(native_stubs)]
    fn plants_and_rabbit_holes_stay_with_the_distance_model() {
        const NONE: u32 = 1 << 31;
        let stays = |object_flags, build_categories| {
            stays_with_distance_model(&objd::Object {
                object_flags,
                build_categories,
                ..Default::default()
            })
        };
        for flag in [7, 18, 31] {
            assert!(stays(1 << flag, NONE), "flag {flag}");
        }
        for category in [0x200, 0x400, 0x800] {
            assert!(stays(0, category), "category {category:#x}");
        }
        // A rug, a rock, and a record of no build category.
        for category in [0x1000, 0x2000, NONE, 0] {
            assert!(!stays(0x42, category), "category {category:#x}");
        }
    }

    #[test]
    fn a_damaged_record_costs_only_its_own_product() {
        let key = Tgi {
            type_id: types::OBJD,
            group: 0,
            instance: 7,
        };
        let damaged = || record(key, Ok(Some(Cow::Borrowed(&[0x1a, 0, 0][..]))), |_| true);
        assert!(damaged().is_none());
        assert!(record(key, Err(anyhow::anyhow!("bad stream")), |_| true).is_none());
        assert!(record(key, Ok(None), |_| true).is_none());
        // The paired record still answers.
        let pair = Tgi {
            group: 0x0800_0000,
            ..key
        };
        let found = find_product(key, |asked| {
            Ok(if asked == pair {
                Some(Product::new(asked, objd::Object::default()))
            } else {
                damaged()
            })
        });
        assert_eq!(found.unwrap().map(|product| product.key), Some(pair));
    }

    /// A record of one design, with the first key of its table as the model.
    fn stored(price: f32, design: &[u8], model: Tgi) -> Vec<u8> {
        let mut body = 1u32.to_le_bytes().to_vec();
        body.push(1);
        body.extend((design.len() as u32).to_le_bytes());
        body.extend(design);
        body.extend(5u32.to_le_bytes());
        body.extend(10u32.to_le_bytes());
        body.extend([0; 18]);
        body.extend(price.to_le_bytes());
        body.extend([0; 27 + 62]);
        let mut bytes = Vec::new();
        for word in [0x15, 4 + body.len() as u32, 4 + 16] {
            bytes.extend(word.to_le_bytes());
        }
        bytes.extend(body);
        for word in [1, model.type_id, model.group] {
            bytes.extend(word.to_le_bytes());
        }
        bytes.extend(model.instance.to_le_bytes());
        bytes
    }

    #[test]
    fn lists_and_lookups_answer_with_the_record_of_the_highest_package() -> Result<()> {
        let objd = |group, instance| Tgi {
            type_id: types::OBJD,
            group,
            instance,
        };
        let model = |instance| Tgi {
            type_id: types::OBJK,
            group: 0,
            instance,
        };
        const PAIRED: u32 = 0x0800_0000;
        const CUSTOM: u32 = 0x0100_0000;
        let priced = |price| stored(price, b"", model(1));
        let temp = tempfile::tempdir()?;
        let source = |name: &str, priority, records: &[(Tgi, Vec<u8>)]| -> Result<_> {
            let mut writer = oh_dbpf::PackageWriter::new();
            for (key, bytes) in records {
                writer.add(*key, bytes, false)?;
            }
            let path = temp.path().join(name);
            std::fs::write(&path, writer.finish()?)?;
            Ok(oh_vfs::Source::new(path, priority))
        };
        let game = source(
            "game.package",
            0,
            &[
                (objd(0, 1), priced(10.)),
                (objd(0, 2), priced(10.)),
                (objd(PAIRED, 3), priced(10.)),
                (model(1), Vec::new()),
            ],
        )?;
        let mods = source(
            "mod.package",
            500,
            &[
                (objd(0, 1), priced(20.)),
                (objd(0, 2), vec![0x15, 0, 0]),
                (objd(CUSTOM, 4), priced(20.)),
                (objd(CUSTOM, 5), stored(20., b"", model(9))),
            ],
        )?;
        let store = source("store.package", -1200, &[(objd(0, 6), priced(30.))])?;
        let installed = Vfs::new(vec![game.clone()])?;
        let player = Vfs::new(vec![game, mods, store])?;

        let look = |key| {
            let found = find_product(key, |key| Ok(installed_product(&player, key)));
            found.unwrap().map(|found| (found.key, found.object.price))
        };
        assert_eq!(look(objd(0, 1)), Some((objd(0, 1), 20.)));
        // The game's own copy does not stand in for the damaged one.
        assert_eq!(look(objd(0, 2)), None);
        // A product carries its own key, not the one that was asked for.
        assert_eq!(look(objd(0, 3)), Some((objd(PAIRED, 3), 10.)));
        assert_eq!(look(objd(CUSTOM, 4)), Some((objd(CUSTOM, 4), 20.)));
        assert_eq!(look(objd(CUSTOM, 5)), None);
        assert_eq!(look(objd(0, 6)), Some((objd(0, 6), 30.)));

        let listed: Vec<_> = lists::object_products(&installed, &player)
            .iter()
            .map(|row| (row.key, row.object.price))
            .collect();
        assert_eq!(listed, [(objd(0, 1), 20.), (objd(PAIRED, 3), 10.)]);
        Ok(())
    }

    #[test]
    fn a_damaged_design_in_a_whole_record_is_an_empty_string() {
        let key = Tgi {
            type_id: types::OBJD,
            group: 0,
            instance: 8,
        };
        let whole = stored(10., b"<preset/>", key);
        let damaged = stored(10., b"B\0\x01", key);
        for bytes in [&whole, &damaged] {
            let product = record(key, Ok(Some(Cow::Borrowed(bytes))), |_| true);
            assert_eq!(product.unwrap().object.preset_ids, [5]);
        }
        let text = |bytes| presets::embedded_xml(key, Ok(Cow::Borrowed(bytes)), 0);
        assert!(text(&whole[..]).is_some());
        assert_eq!(text(&damaged[..]), None);
        let closed = Err(anyhow::anyhow!("in use"));
        assert_eq!(presets::embedded_xml(key, closed, 0), None);
    }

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
                object: Arc::new(objd::Object {
                    object_flags,
                    wall_placement,
                    secondary_flags: u32::MAX,
                    movement_flags: u32::MAX,
                    ..Default::default()
                }),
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

    /// `RelicStoreRegister` of the holiday towns asks for the model when it is
    /// created. Without the operation each register ends in a refusal.
    #[test]
    #[cfg(native_stubs)]
    fn a_product_names_the_model_of_its_script_object() -> Result<()> {
        let _world = crate::saved_native_reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let key = |type_id, instance| Tgi {
            type_id,
            group: 0x0800_0000,
            instance,
        };
        let words = |words: &[u32]| {
            words
                .iter()
                .flat_map(|w| w.to_le_bytes())
                .collect::<Vec<_>>()
        };
        let model = key(types::VPXY, 0x2_0000_0005);
        let mut writer = oh_dbpf::PackageWriter::new();
        for (instance, name) in [(5, b"modelKey"), (6, b"otherKey")] {
            let mut body = vec![0, 1];
            body.extend(words(&[8]));
            body.extend(name);
            body.push(1);
            body.extend(words(&[0]));
            let mut objk = words(&[7, 4 + body.len() as u32, 20]);
            objk.extend(body);
            objk.extend(words(&[1, model.type_id, model.group, 5, 2]));
            writer.add(key(types::OBJK, instance), &objk, false)?;
        }
        let package = oh_dbpf::Package::from_bytes(writer.finish()?)?;
        let _mount = crate::save_resource_scope::mount_saved_world(package.into(), None, None)?;
        let ask = |kind, link| {
            let object = objd::Object {
                model_link: link,
                ..Default::default()
            };
            let product = Product::new(key(kind, 1), object);
            let handle = PRODUCTS.lock().unwrap().retain(product).unwrap();
            let (mut word, mut id, mut group, mut type_id) = (9_u32, 10_u64, 11_u32, 12_u32);
            unsafe {
                generic(
                    handle,
                    MODEL_KEY,
                    ptr::from_mut(&mut word).cast(),
                    ptr::from_mut(&mut id).cast(),
                    ptr::from_mut(&mut group).cast(),
                    ptr::from_mut(&mut type_id).cast(),
                    ptr::null_mut(),
                )
            };
            PRODUCTS.lock().unwrap().live.remove(&handle);
            (word, id, group, type_id)
        };
        let link = |instance| Some(key(types::OBJK, instance));
        let found = (1, model.instance, model.group, model.type_id);
        assert_eq!(ask(types::OBJD, link(5)), found);
        // An object without a model clears only the word.
        for absent in [link(6), None] {
            assert_eq!(ask(types::OBJD, absent), (0, 10, 11, 12));
        }
        assert_eq!(ask(types::ROOF_STYLE, link(5)), (9, 10, 11, 12));
        Ok(())
    }

    #[test]
    fn catalog_byrefs_keep_the_other_outputs_intact() {
        let product = Product::new(
            Tgi {
                type_id: types::OBJD,
                group: 0,
                instance: 17,
            },
            objd::Object {
                room_categories: 4,
                function_categories: 16,
                build_categories: 3,
                stealable: true,
                environment_score: -2.5,
                first_subcategories: 0x1_0000_0020,
                second_subcategories: 0x2_0000_0400,
                placement_masks: 0x5_0000_0001,
                name_key: 0x3_0000_0000,
                ..Default::default()
            },
        );
        let handle = PRODUCTS.lock().unwrap().retain(product).unwrap();
        let query = |op| {
            let mut word = u32::MAX;
            let mut id = u64::MAX;
            let mut value = 7f32;
            unsafe {
                generic(
                    handle,
                    op,
                    ptr::from_mut(&mut word).cast(),
                    ptr::from_mut(&mut id).cast(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::from_mut(&mut value).cast(),
                )
            };
            (word, id, value)
        };
        assert_eq!(query(6), (u32::MAX, u64::MAX, -2.5));
        for (op, expected) in [(8, 1), (9, 0), (10, 4), (11, 16), (12, 3)] {
            assert_eq!(query(op), (expected, u64::MAX, 7.));
        }
        for (op, expected) in [
            (13, 0x1_0000_0020),
            (14, 0x5_0000_0001),
            (36, 0x2_0000_0400),
            (39, 0x3_0000_0000),
        ] {
            assert_eq!(query(op), (u32::MAX, expected, 7.));
        }
        query(4);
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
            let product = Product::new(key, objd::Object::default());
            (
                products.retain(product.clone()).unwrap(),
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
        let product = index_object_links(&vfs)[&objk].clone();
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
