//! Managed buy/build list preparation. Sort on the unscaled catalog
//! price, then allocate independent product references for the caller.
use super::{objd, record_unimplemented, resources, types, Product, Tgi, PRODUCTS};
use std::{cmp::Ordering, ffi::c_void, ptr, sync::OnceLock};

/// Lists retain product handles until the selected ABI owns the entire
/// result. Failure at this last step must also release the new handles.
#[derive(Clone, Copy)]
pub(crate) enum Output {
    Mono,
    Variant,
}

impl Output {
    pub(super) fn encode(self, words: &[u32]) -> anyhow::Result<*mut c_void> {
        match self {
            Self::Mono => crate::slots::allocate_words(words),
            Self::Variant => {
                let result = crate::native::variant::words(words);
                anyhow::ensure!(!result.is_null(), "cannot allocate catalog VARIANT");
                Ok(result)
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Filters {
    pub buy: u32,
    pub build: u32,
    pub functions: [u64; 2],
    pub room_types: u64,
    pub excluded_types: u64,
    pub rooms: u32,
    pub excluded_rooms: u32,
}

impl Filters {
    pub(super) fn includes(self, o: &objd::Object) -> bool {
        let functions = [o.first_subcategories, o.second_subcategories];
        let accepts = self.functions == [u64::MAX; 2]
            || self
                .functions
                .into_iter()
                .zip(functions)
                .any(|(mask, bits)| mask != u64::MAX && mask & bits != 0);
        accepts
            && self.rooms & o.room_categories != 0
            && self.excluded_rooms & o.room_categories == 0
            && self.buy & o.function_categories != 0
            && self.build & o.build_categories != 0
            && self.room_types & o.placement_masks != 0
            && self.excluded_types & o.placement_masks == 0
    }
    fn rank(self, o: &objd::Object) -> u32 {
        let first = |mask: u64| {
            if mask == 0 {
                0
            } else {
                mask.trailing_zeros() + 1
            }
        };
        if self.build != 0xefff_ffff {
            return first(u64::from(self.build & o.build_categories));
        }
        if self.room_types != u64::MAX {
            return first(self.room_types & o.placement_masks);
        }
        let a = first(self.functions[0] & o.first_subcategories);
        let b = first(self.functions[1] & o.second_subcategories);
        if a != 0 || b == 0 {
            a
        } else {
            64 + b
        }
    }
}

pub(super) fn key_order(k: Tgi) -> (u32, u32, u32, u32) {
    (
        k.instance as u32,
        (k.instance >> 32) as u32,
        k.group,
        k.type_id,
    )
}

fn name(o: &objd::Object) -> Option<Vec<u16>> {
    if o.name_key == 0xcbf2_9ce4_8422_2325 {
        return Some(o.internal_name.encode_utf16().collect());
    }
    Some(
        crate::saved_native_reader::component_queries::localized(o.name_key)??
            .encode_utf16()
            .collect(),
    )
}

fn compare(a: &Product, b: &Product, filters: Option<Filters>, names: bool) -> Ordering {
    let x = &a.object;
    let y = &b.object;
    a.key
        .type_id
        .cmp(&b.key.type_id)
        .then_with(|| filters.map_or(Ordering::Equal, |f| f.rank(x).cmp(&f.rank(y))))
        .then_with(|| x.sort_priority.cmp(&y.sort_priority))
        .then_with(|| x.price.partial_cmp(&y.price).unwrap_or(Ordering::Equal))
        .then_with(|| {
            if names {
                name(x)
                    .zip(name(y))
                    .map_or(Ordering::Equal, |(l, r)| l.cmp(&r))
            } else {
                Ordering::Equal
            }
        })
        .then_with(|| key_order(a.key).cmp(&key_order(b.key)))
}

// The engine compares names only when both translations are present.
// Mixed missing and translated labels can violate transitivity. Match the
// original pairings explicitly instead of using a total-order library sort.
fn merge<'a>(
    rows: &mut [&'a Product],
    work: &mut [&'a Product],
    filters: Option<Filters>,
    names: bool,
) {
    if rows.len() < 2 {
        return;
    }
    let mid = rows.len() / 2;
    let (left, right) = rows.split_at_mut(mid);
    merge(left, &mut work[..mid], filters, names);
    merge(right, &mut work[mid..], filters, names);
    let (mut i, mut j) = (0, 0);
    for output in work.iter_mut() {
        if i < left.len()
            && (j == right.len() || compare(right[j], left[i], filters, names) != Ordering::Less)
        {
            *output = left[i];
            i += 1;
        } else {
            *output = right[j];
            j += 1;
        }
    }
    rows.copy_from_slice(work);
}

fn deliver(
    mut rows: Vec<&Product>,
    filters: Option<Filters>,
    names: bool,
    entry: &'static str,
    output: Output,
) -> *mut c_void {
    let mut work = rows.clone();
    merge(&mut rows, &mut work, filters, names);
    transfer(rows.into_iter().map(|p| (p, None)), entry, output)
}

fn transfer<'a>(
    rows: impl ExactSizeIterator<Item = (&'a Product, Option<u32>)>,
    entry: &'static str,
    output: Output,
) -> *mut c_void {
    let Ok(mut products) = PRODUCTS.lock() else {
        record_unimplemented(entry);
        return ptr::null_mut();
    };
    let mut words = Vec::with_capacity(rows.len());
    let first = products.sequence;
    for (product, preset) in rows {
        let Some(handle) = products.retain(product.clone()) else {
            products.live.retain(|h, _| (*h & 0x00ff_ffff) <= first);
            record_unimplemented(entry);
            return ptr::null_mut();
        };
        words.push(handle);
        if let Some(id) = preset {
            words.push(id);
        }
    }
    output.encode(&words).unwrap_or_else(|_| {
        products.live.retain(|h, _| (*h & 0x00ff_ffff) <= first);
        record_unimplemented(entry);
        ptr::null_mut()
    })
}

fn finish_order(a: (&Product, objd::FinishPreset), b: (&Product, objd::FinishPreset)) -> Ordering {
    a.1.group
        .cmp(&b.1.group)
        .then_with(|| {
            if a.1.group == 0 {
                a.0.object
                    .price
                    .partial_cmp(&b.0.object.price)
                    .unwrap_or(Ordering::Equal)
            } else {
                a.1.order.cmp(&b.1.order)
            }
        })
        .then_with(|| key_order(a.0.key).cmp(&key_order(b.0.key)))
}

pub(crate) fn surface_presets(kind: u32, mask: u32) -> *mut c_void {
    surface_presets_to(kind, mask, Output::Mono)
}

pub(crate) fn surface_presets_to(kind: u32, mask: u32, output: Output) -> *mut c_void {
    let Some(index) = surfaces() else {
        return ptr::null_mut();
    };
    let mut rows = Vec::new();
    for product in index {
        let Some(surface) = &product.object.finish else {
            continue;
        };
        if kind != surface.kind {
            continue;
        }
        let list = super::presets::List::new(product.key, &product.object);
        for (i, id) in list.ids().enumerate() {
            let bits = list.query(22, i as u32);
            let effective = if bits == 0 { 2 } else { bits };
            if mask & effective == 0 {
                continue;
            }
            let metadata = list
                .index(id)
                .and_then(|j| surface.presets.get(j))
                .copied()
                .unwrap_or_default();
            rows.push((product, id, metadata));
        }
    }
    rows.sort_by(|a, b| finish_order((a.0, a.2), (b.0, b.2)));
    let entry = if kind == 1 {
        "UserToolUtils_GetFloorPatternPresetListByTypeImpl"
    } else {
        "UserToolUtils_GetWallPatternPresetListByTypeImpl"
    };
    transfer(
        rows.into_iter().map(|(p, id, _)| (p, Some(id))),
        entry,
        output,
    )
}

pub(super) fn objects() -> Option<&'static [Product]> {
    static INDEX: OnceLock<Vec<Product>> = OnceLock::new();
    let game = resources::catalog_index()?;
    let player = resources::player_vfs().ok()?;
    Some(INDEX.get_or_init(|| object_products(game, player)))
}

/// The objects of the game, each with the record that a lookup of its key
/// finds: a mod changes the price in the list and at the till alike.
pub(super) fn object_products(game: &oh_vfs::Vfs, player: &oh_vfs::Vfs) -> Vec<Product> {
    let mut rows: Vec<_> = game
        .iter_type(types::OBJD)
        .filter_map(|resource| super::installed_product(player, resource.tgi()))
        .collect();
    rows.sort_by_key(|row| key_order(row.key));
    rows
}

pub(super) fn surfaces() -> Option<&'static [Product]> {
    static INDEX: OnceLock<Vec<Product>> = OnceLock::new();
    let vfs = resources::catalog_index()?;
    Some(INDEX.get_or_init(|| {
        let mut rows: Vec<_> = vfs
            .iter_type(oh_formats::catalog_wall::FINISH_TYPE)
            .filter_map(|resource| {
                let object = objd::finish_product(&vfs.read(&resource).ok()?).ok()?;
                Some(Product::new(resource.tgi(), object))
            })
            .collect();
        rows.sort_by_key(|row| key_order(row.key));
        rows
    }))
}

pub(super) fn surface_key(kind: u32, key: Tgi) -> Option<Product> {
    surfaces()?
        .iter()
        .find(|p| p.key == key && p.object.finish.as_ref().is_some_and(|f| f.kind == kind))
        .cloned()
}

pub(crate) fn surface_products(kind: u32, mask: u32) -> *mut c_void {
    surface_products_to(kind, mask, Output::Mono)
}

pub(crate) fn surface_products_to(kind: u32, mask: u32, output: Output) -> *mut c_void {
    let Some(index) = surfaces() else {
        return ptr::null_mut();
    };
    let rows = index
        .iter()
        .filter(|p| {
            p.object
                .finish
                .as_ref()
                .is_some_and(|f| f.kind == kind && f.category & mask != 0)
        })
        .collect();
    let name = if kind == 1 {
        "UserToolUtils_GetFloorPatternProductListByTypeImpl"
    } else {
        "UserToolUtils_GetWallPatternProductListByTypeImpl"
    };
    deliver(rows, None, true, name, output)
}

pub(crate) fn category(handle: u32, category: u32) -> u32 {
    if !matches!(category, 1 | 2) {
        return 0;
    }
    PRODUCTS
        .lock()
        .ok()
        .and_then(|products| Some(products.live.get(&handle)?.object.finish.as_ref()?.category))
        .unwrap_or(0)
}

fn family(category: u32) -> Option<u32> {
    use oh_formats::{catalog_foundation, catalog_wall, objd::build};
    Some(match category {
        0 => catalog_wall::TYPE,
        3 => catalog_foundation::TYPE,
        6 => types::ROOF_STYLE,
        7 => types::ROOF_PATTERN,
        8 | 26 => build::FENCE,
        15 => build::SCULPT,
        16 => types::STAIR_STYLE,
        17 => types::RAILING_STYLE,
        18 => build::PAINT,
        19 => build::FIREPLACE,
        23 => build::WATER,
        31 | 32 => build::CURVE,
        _ => return None,
    })
}

fn structural(category: u32) -> Option<&'static [Product]> {
    static STORE: [OnceLock<Vec<Product>>; 32] = [const { OnceLock::new() }; 32];
    let ty = family(category)?;
    let vfs = resources::catalog_index()?;
    let slot = match category {
        26 => 8,
        32 => 31,
        n => n,
    };
    Some(STORE[slot as usize].get_or_init(|| {
        let mut items: Vec<_> = vfs
            .iter_type(ty)
            .filter_map(|r| {
                let product = objd::build::product(ty, &vfs.read(&r).ok()?).ok()?;
                Some(Product::new(r.tgi(), product))
            })
            .collect();
        items.sort_by_key(|row| key_order(row.key));
        items
    }))
}

pub(crate) fn collection_key(key: Tgi) -> Tgi {
    if key.type_id == types::OBJD {
        if let Some(product) = structural(19).and_then(|items| {
            items.iter().find(|item| {
                item.object.build.and_then(|fields| fields.fireplace_object) == Some(key)
            })
        }) {
            return product.key;
        }
    }
    key
}

/// The catalog category and the selected tool use different numbers for
/// ceilings, half walls and surface products.
pub(crate) fn collection_tool(key: Tgi) -> Option<u32> {
    use oh_formats::{catalog_wall::FINISH_TYPE, objd::build};
    Some(match key.type_id {
        build::FENCE => 8,
        types::STAIR_STYLE => 16,
        types::RAILING_STYLE => 17,
        build::FIREPLACE => 19,
        FINISH_TYPE => match collection_product(key)?.object.finish.as_ref()?.kind {
            1 => 2,
            2 => 1,
            _ => return None,
        },
        _ => 4,
    })
}

pub(crate) fn blueprint_key(key: Tgi) -> Option<Tgi> {
    let product = super::resolve(key).ok()??;
    let data = resources::read_installed_resource(product.key).ok()?;
    objd::build::blueprint(&data).ok()?
}

pub(crate) fn stair_owner() -> Option<Tgi> {
    helper("StairsHelper", "Sims3.Gameplay.Core.Stairs")
}

pub(crate) fn platform_owner() -> Option<Tgi> {
    helper("PlatformHelper", "Sims3.Gameplay.Core.Platform")
}

pub(crate) fn pool_owner() -> Option<Tgi> {
    helper("PoolHelper", "Sims3.Gameplay.Pools.Pool")
}

pub(crate) fn fountain_owner() -> Option<Tgi> {
    helper(
        "FountainHelper",
        "Sims3.Gameplay.Objects.Environment.BuildableFountain",
    )
}

/// The object that the engine places for a built part. The original finds it
/// by the number that the installed name table gives the name; the catalog
/// name of the product is a text key.
fn helper(name: &str, class: &str) -> Option<Tgi> {
    let number = resources::guid_by_name(Some(name));
    objects()?.iter().find_map(|product| {
        if product.key.group != 0 || product.key.instance != number {
            return None;
        }
        let data = resources::read_installed_resource(product.object.model_link?).ok()?;
        let script = objd::parse_objk_script_class(&data).ok()??;
        (script == class).then_some(product.key)
    })
}

pub(crate) fn wall_product(kind: u32) -> Option<Tgi> {
    structural(0)?
        .iter()
        .find(|p| {
            resources::read_installed_resource(p.key)
                .ok()
                .and_then(|data| oh_formats::catalog_wall::parse(&data).ok())
                .is_some_and(|wall| wall.kind == kind)
        })
        .map(|p| p.key)
}

/// The wall that the tools and the room plans take when nobody names one. The
/// catalog has a free test wall of the same kind.
fn standard_wall() -> Option<Tgi> {
    let named = Tgi {
        type_id: oh_formats::catalog_wall::TYPE,
        group: 0,
        instance: oh_formats::catalog_wall::NORMAL,
    };
    building_product(named)
        .map(|row| row.key)
        .or_else(|| wall_product(1))
}

pub(crate) fn tool_default(id: u32) -> Option<Tgi> {
    let item = match id {
        0 => return standard_wall(),
        1 | 2 => surfaces()?
            .iter()
            .find(|p| p.object.finish.as_ref().is_some_and(|f| f.kind == 3 - id))?,
        20 => objects()?
            .iter()
            .find(|p| p.object.build_categories & 16 != 0)?,
        _ => {
            let category = if id == 30 { 26 } else { id };
            structural(category)?
                .iter()
                .find(|p| within(category, false, p))?
        }
    };
    Some(item.key)
}

/// A wall, a covering or another part of a building under exactly this key.
pub(super) fn building_product(key: Tgi) -> Option<Product> {
    let rows = if key.type_id == oh_formats::catalog_wall::FINISH_TYPE {
        surfaces()?
    } else {
        structural((0..32).find(|&category| family(category) == Some(key.type_id))?)?
    };
    rows.binary_search_by_key(&key_order(key), |row| key_order(row.key))
        .ok()
        .map(|index| rows[index].clone())
}

/// The foundation that a deck sector names by the low half of its instance.
pub(crate) fn deck_product(ordinal: i32) -> Option<Tgi> {
    let mut rows = structural(3)?.iter();
    rows.find(|row| row.key.instance as i32 == ordinal)
        .map(|row| row.key)
}

pub(crate) fn foundation_product(kind: u32) -> Option<Tgi> {
    structural(3)?
        .iter()
        .find(|p| p.object.build.is_some_and(|b| b.kind == kind))
        .map(|p| p.key)
}

pub(crate) fn fireplace_object(key: Tgi) -> Option<Tgi> {
    lookup(19, key)?.object.build?.fireplace_object
}

fn collection_product(key: Tgi) -> Option<&'static Product> {
    use oh_formats::{catalog_wall::FINISH_TYPE, objd::build};
    let rows = match key.type_id {
        types::OBJD => objects()?,
        FINISH_TYPE => surfaces()?,
        build::FENCE => structural(8)?,
        types::STAIR_STYLE => structural(16)?,
        types::RAILING_STYLE => structural(17)?,
        build::FIREPLACE => structural(19)?,
        _ => return None,
    };
    let find = |k| {
        rows.binary_search_by_key(&key_order(k), |p| key_order(p.key))
            .ok()
            .map(|i| &rows[i])
    };
    find(key).or_else(|| match key.type_id {
        types::OBJD if key.group & 0xf000_0000 == 0 => find(Tgi {
            group: key.group ^ 0x0800_0000,
            ..key
        }),
        types::STAIR_STYLE | types::RAILING_STYLE | build::FIREPLACE => rows.first(),
        _ => None,
    })
}

/// Unlike a category query the script already chose the display order.
pub(crate) fn collection(items: &[(Tgi, u32)]) -> *mut c_void {
    collection_for(items, false)
}

pub(crate) fn collection_for(items: &[(Tgi, u32)], variant: bool) -> *mut c_void {
    let rows: Vec<_> = items
        .iter()
        .filter_map(|&(key, preset)| Some((collection_product(key)?, Some(preset))))
        .collect();
    let entry = "UserToolUtils_GetCollectionPresetListImpl";
    let output = if variant {
        Output::Variant
    } else {
        Output::Mono
    };
    transfer(rows.into_iter(), entry, output)
}

/// Startup generation consumes the same winning products and designs as
/// Build/Buy, without allocating any managed catalog handles.
pub(crate) fn visit_thumbnails(category: u32, mut visit: impl FnMut(Tgi, Option<u64>)) {
    let records = match category {
        1 | 2 => surfaces(),
        4 => objects(),
        _ => structural(category),
    };
    let Some(records) = records else { return };
    for row in records {
        if row
            .object
            .finish
            .as_ref()
            .is_some_and(|finish| finish.kind != category)
        {
            continue;
        }
        let key = row.key;
        let replacement = row.object.thumbnail_instance;
        visit(key, replacement);
        if objd::build::preset_section(key.type_id).is_some() {
            for preset in super::presets::List::new(key, &row.object).ids() {
                let group = (key.group & 0xff00_0000) | (preset & 0x00ff_ffff);
                visit(Tgi { group, ..key }, replacement);
            }
        }
    }
}

pub(super) fn lookup(category: u32, key: Tgi) -> Option<Product> {
    let index = structural(category)?;
    let result = index
        .iter()
        .find(|p| p.key == key)
        .or_else(|| match category {
            0 | 7 | 16..=19 => index.first(),
            _ => None,
        })?;
    let fields = result.object.build?;
    if matches!(category, 8 | 26) && fields.half_wall != (category == 26) {
        return None;
    }
    Some(result.clone())
}

fn within(category: u32, all_fences: bool, product: &Product) -> bool {
    let Some(fields) = product.object.build else {
        return false;
    };
    match category {
        8 if all_fences => true,
        8 | 26 => fields.half_wall == (category == 26),
        31 | 32 => {
            fields.foundation_id != u32::MAX
                && structural(3)
                    .and_then(|rows| {
                        rows.iter()
                            .find(|p| p.key.instance as u32 == fields.foundation_id)
                    })
                    .and_then(|p| p.object.build)
                    .is_some_and(|deck| deck.kind == if category == 31 { 3 } else { 6 })
        }
        _ => true,
    }
}

pub(crate) fn list(category: u32, set: Option<u32>) -> *mut c_void {
    list_to(category, set, Output::Mono)
}

pub(crate) fn list_to(category: u32, set: Option<u32>, output: Output) -> *mut c_void {
    if set == Some(0) || (set.is_some() && category > 20 && category != 23) {
        return ptr::null_mut();
    }
    let rows = match category {
        1 | 2 => surfaces(),
        4 | 20 => objects(),
        _ => structural(category),
    };
    let Some(rows) = rows else {
        return ptr::null_mut();
    };
    let chosen = rows
        .iter()
        .filter(|p| {
            if set.is_some_and(|v| p.object.product_set != v) {
                return false;
            }
            match category {
                1 | 2 => p
                    .object
                    .finish
                    .as_ref()
                    .is_some_and(|f| f.kind == 3 - category),
                4 | 20 => (p.object.build_categories & 16 != 0) == (category == 20),
                _ => within(category, set.is_some(), p),
            }
        })
        .collect();
    deliver(
        chosen,
        None,
        category != 23,
        if set.is_some() {
            "UserToolUtils_GetProductSetImpl"
        } else {
            "UserToolUtils_GetProductListImpl"
        },
        output,
    )
}

pub(crate) fn special(category: u32, mask: u32, detail: i32) -> *mut c_void {
    special_to(category, mask, detail, Output::Mono)
}

pub(crate) fn special_to(category: u32, mask: u32, detail: i32, output: Output) -> *mut c_void {
    let Some(rows) = structural(category) else {
        return ptr::null_mut();
    };
    let chosen = rows
        .iter()
        .filter(|p| {
            p.object.build.is_some_and(|v| match category {
                3 => v.kind == mask && (detail == -1 || v.subcategory == detail as u32),
                6 => i32::from(v.diagonal) == detail,
                18 => v.subcategory == mask,
                _ => false,
            })
        })
        .collect();
    let name = match category {
        3 => "UserToolUtils_GetDeckProductListByTypeImpl",
        6 => "UserToolUtils_GetRoofProductListImpl",
        _ => "UserToolUtils_GetTerrainProductListByCategoryImpl",
    };
    deliver(chosen, None, true, name, output)
}

pub(crate) fn filtered(filters: Filters) -> *mut c_void {
    filtered_to(filters, Output::Mono)
}

pub(crate) fn filtered_to(filters: Filters, output: Output) -> *mut c_void {
    let Some(entries) = objects() else {
        return ptr::null_mut();
    };
    let rows = entries
        .iter()
        .filter(|row| filters.includes(&row.object))
        .collect();
    deliver(
        rows,
        Some(filters),
        true,
        "UserToolUtils_GetObjectProductListFilteredImpl",
        output,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variant_lists_contain_ui4_words_without_the_mono_length_prefix() {
        use crate::native::{safearray, variant};
        let pairs = [0x4500_0001, 3, 0x4500_0002, 0x0080_0001];
        for words in [pairs.as_slice(), &[]] {
            let result = Output::Variant.encode(words).unwrap();
            // SAFETY: the test holds the only reference to this variant.
            unsafe {
                let array = variant::payload(result, 0x2013);
                assert_eq!(safearray::read::<u32>(array), Some(Some(words.to_vec())));
                assert_eq!(safearray::read::<i32>(array), None);
                variant::destroy(result);
            }
        }
        assert!(Output::Mono.encode(&[]).unwrap().is_null());
    }

    fn mask() -> Filters {
        Filters {
            buy: u32::MAX,
            build: 0xefff_ffff,
            functions: [u64::MAX; 2],
            rooms: u32::MAX,
            excluded_rooms: 0,
            room_types: u64::MAX,
            excluded_types: 0,
        }
    }
    fn product(id: u64, price: f32, priority: i32) -> Product {
        Product::new(
            Tgi {
                type_id: types::OBJD,
                instance: id,
                group: 0,
            },
            objd::Object {
                name_key: 0xcbf2_9ce4_8422_2325,
                price,
                sort_priority: priority,
                first_subcategories: 4,
                second_subcategories: 2,
                room_categories: 9,
                placement_masks: 0x1_0000_0008,
                ..Default::default()
            },
        )
    }
    #[test]
    fn finish_groups_override_price_only_inside_a_numbered_group() {
        let a = product(1, 50., 1);
        let b = product(2, 20., 0);
        let mut first = objd::FinishPreset {
            group: 0,
            order: 2,
            subsort: 0,
        };
        let mut second = objd::FinishPreset {
            group: 0,
            order: 3,
            subsort: 0,
        };
        assert!(finish_order((&a, first), (&b, second)).is_gt());
        second.group = 1;
        assert!(finish_order((&a, first), (&b, second)).is_lt());
        first.group = 1;
        assert!(finish_order((&a, first), (&b, second)).is_lt());
    }

    #[test]
    fn category_alternatives_do_not_override_exclusions() {
        let row = product(1, 22., 0);
        let mut f = mask();
        f.functions = [1, 2];
        assert!(f.includes(&row.object));
        f.functions = [1, u64::MAX];
        assert!(!f.includes(&row.object));
        f.functions = [4, 0];
        assert!(f.includes(&row.object));
        f.excluded_rooms = 8;
        assert!(!f.includes(&row.object));
        f.excluded_rooms = 0;
        f.excluded_types = 1 << 32;
        assert!(!f.includes(&row.object));
    }
    #[test]
    fn priority_price_and_low_instance_word_are_distinct_keys() {
        let input = [
            product(4, 1., 0),
            product(8, 20., -1),
            product(2, 2., 0),
            product(1 << 32, 1., 0),
        ];
        let mut rows: Vec<_> = input.iter().collect();
        let mut work = rows.clone();
        merge(&mut rows, &mut work, Some(mask()), true);
        assert_eq!(
            rows.iter().map(|row| row.key.instance).collect::<Vec<_>>(),
            [8, 1 << 32, 4, 2]
        );
    }
}
