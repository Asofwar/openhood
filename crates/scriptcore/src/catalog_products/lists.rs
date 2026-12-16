//! Managed buy/build list preparation. Sort on the unscaled catalog
//! price, then allocate independent product references for the caller.
use super::{objd, record_unimplemented, resources, types, Product, Tgi, PRODUCTS};
use std::{cmp::Ordering, ffi::c_void, ptr, sync::OnceLock};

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
    fn includes(self, o: &objd::Object) -> bool {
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
) -> *mut c_void {
    let mut work = rows.clone();
    merge(&mut rows, &mut work, filters, names);
    let Ok(mut products) = PRODUCTS.lock() else {
        record_unimplemented(entry);
        return ptr::null_mut();
    };
    let mut handles = Vec::with_capacity(rows.len());
    for product in rows {
        if let Some(handle) = products.retain(product.clone()) {
            handles.push(handle);
        } else {
            for handle in handles {
                products.live.remove(&handle);
            }
            record_unimplemented(entry);
            return ptr::null_mut();
        }
    }
    crate::slots::allocate_words(&handles).unwrap_or_else(|_| {
        for handle in handles {
            products.live.remove(&handle);
        }
        record_unimplemented(entry);
        ptr::null_mut()
    })
}

fn objects() -> Option<&'static [Product]> {
    static INDEX: OnceLock<Vec<Product>> = OnceLock::new();
    let vfs = resources::catalog_index()?;
    Some(INDEX.get_or_init(|| {
        let mut rows: Vec<_> = vfs
            .iter_type(types::OBJD)
            .filter_map(|resource| {
                let key = resource.tgi();
                let object = objd::catalog_entry(&vfs.read(&resource).ok()?).ok()?;
                if key.group & 0x0100_0000 != 0
                    && !object.model_link.is_some_and(|k| vfs.get(&k).is_some())
                {
                    return None;
                }
                Some(Product::new(key, object))
            })
            .collect();
        rows.sort_by_key(|row| key_order(row.key));
        rows
    }))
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
    deliver(rows, None, true, name)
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

pub(crate) fn filtered(filters: Filters) -> *mut c_void {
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
    )
}

#[cfg(test)]
mod tests {
    use super::*;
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
