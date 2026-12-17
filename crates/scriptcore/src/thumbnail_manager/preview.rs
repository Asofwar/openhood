//! The rotating build/buy preview uses model camera overrides, not collision bounds.
use crate::{native, object_factory::saved_or_catalog, resources, saved_native_reader, slots};
use oh_dbpf::Tgi;
use oh_formats::{objd, types};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::c_void,
    ptr::null_mut,
    sync::OnceLock,
};

type Bounds = [f32; 6];
type Models = BTreeMap<u32, Option<Bounds>>;

fn coordinates(raw: &str) -> Option<Bounds> {
    let mut fields = raw.strip_prefix('(')?.strip_suffix(')')?.split(',');
    let mut values = [0f32; 6];
    for value in &mut values {
        *value = fields.next()?.trim().parse().ok()?;
        if !value.is_finite() {
            return None;
        }
    }
    fields.next().is_none().then_some(values)
}

fn read_cameras(models: &mut Models, data: &[u8]) {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let mut name = None;
    let mut is_model = false;
    let mut bound = None;
    for line in text.trim_start_matches('\u{feff}').lines().chain(["[]"]) {
        let line = line.split(';').next().unwrap_or_default().trim();
        if let Some(section) = line.strip_prefix('[') {
            if let Some(key) = name.filter(|_| is_model) {
                // A camera can explicitly use the model's default bounds.
                models.entry(key).or_insert(bound);
            }
            name = section
                .strip_suffix(']')
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(|name| native::model_hash(name.encode_utf16()));
            is_model = false;
            bound = None;
        } else if let Some((property, value)) = line.split_once('=') {
            if property.trim().eq_ignore_ascii_case("HashType") {
                is_model = value.trim().eq_ignore_ascii_case("model");
            } else if property.trim().eq_ignore_ascii_case("PreviewBound") {
                bound = coordinates(value.trim());
            }
        }
    }
}

fn cameras() -> Option<&'static Models> {
    static MODELS: OnceLock<Models> = OnceLock::new();
    let vfs = resources::player_vfs().ok()?;
    Some(MODELS.get_or_init(|| {
        let mut models = Models::new();
        for resource in vfs.type_by_precedence(0x1f88_6ead) {
            if resource.tgi().instance == 0xfc32_fec8_a22c_d8ed {
                if let Ok(bytes) = vfs.read(&resource) {
                    read_cameras(&mut models, &bytes);
                }
            }
        }
        models
    }))
}

fn product(mut key: Tgi) -> Option<objd::Object> {
    key.group &= 0xff00_0000;
    objd::catalog_entry(&saved_or_catalog(key).ok()??).ok()
}

fn model(key: Tgi) -> Option<Tgi> {
    if key.type_id == types::OBJK {
        objd::parse_objk(&saved_or_catalog(key).ok()??).ok()?
    } else {
        Some(key)
    }
}

/// The managed caller is allowed to destroy the temporary backdrop immediately.
pub(super) fn scene_model(guid: u64) -> Option<Tgi> {
    let (catalog, visual) = saved_native_reader::thumbnail_source(guid)?;
    match catalog {
        Some(key) if key.type_id == types::OBJD => product(key)?.model_link.and_then(model),
        Some(key) => model(key),
        None => visual,
    }
}

fn lookup(
    mut source: Tgi,
    models: &Models,
    mut links: impl FnMut(Tgi) -> Option<(Option<Tgi>, Option<Tgi>)>,
) -> Option<Bounds> {
    let mut seen = BTreeSet::new();
    loop {
        let (model, next) = match source.type_id {
            types::MODL => (Some(source), None),
            types::OBJD => {
                source.group &= 0xff00_0000;
                if !seen.insert(source) {
                    return None;
                }
                links(source)?
            }
            _ => return None,
        };
        if let Some(key) = model {
            if let Some(value) = models.get(&(key.instance as u32 & 0x00ff_ffff)) {
                return *value;
            }
        }
        source = next?;
    }
}

fn bounds(guid: u64) -> Option<Bounds> {
    if !super::is_active() {
        return None;
    }
    let (catalog, visual) = saved_native_reader::thumbnail_source(guid)?;
    lookup(catalog.or(visual)?, cameras()?, |key| {
        let item = product(key)?;
        Some((item.model_link.and_then(model), item.diagonal_product))
    })
}

fn encode(
    values: Option<Bounds>,
    allocate: impl FnOnce(&Bounds) -> anyhow::Result<*mut c_void>,
) -> *mut c_void {
    let Some(values) = values else {
        return null_mut();
    };
    allocate(&values).unwrap_or_else(|_| {
        saved_native_reader::record_unimplemented("ThumbnailManager_LookupBBPreviewBound");
        null_mut()
    })
}

pub(crate) fn bound(guid: u64) -> *mut c_void {
    encode(bounds(guid), |values| {
        slots::allocate_words(&values.map(f32::to_bits))
    })
}

/// Ownership of a successful SAFEARRAY(VT_R4) passes to the Automation caller.
pub(crate) fn automation_bound(guid: u64) -> *mut c_void {
    encode(bounds(guid), |values| native::safearray::allocate(values))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(unsafe_code)]
    fn automation_returns_two_xyz_vectors_as_six_floats() {
        let values = [-7.0, -2.5, 0.0, 3.0, 4.0, 11.5];
        let array = encode(Some(values), |data| native::safearray::allocate(data));
        assert!(!array.is_null());
        // SAFETY: The descriptor is owned here and released after both reads.
        let (floats, words) = unsafe {
            let floats = native::safearray::read::<f32>(array);
            let words = native::safearray::read::<u32>(array);
            native::safearray::destroy(array);
            (floats, words)
        };
        assert_eq!(floats, Some(Some(values.to_vec())));
        assert!(words.is_none());
        assert!(encode(None, |_| unreachable!()).is_null());
    }

    fn key(type_id: u32, instance: u64) -> Tgi {
        Tgi {
            type_id,
            instance,
            group: 0x8899_0123,
        }
    }

    #[test]
    fn only_model_overrides_supply_a_pair_of_points() {
        let mut models = Models::new();
        read_cameras(&mut models, b"[item]\nPreviewBound=(-1,2,3,4,5,6) ; active\nHashType=MODEL\n[other]\n; HashType = model\nPreviewBound=(0,0,0,1,1,1)");
        let hash = native::model_hash("ITEM".encode_utf16());
        let id = u64::from(hash) | 0x9999_9999_ee00_0000;
        let expected = Some([-1., 2., 3., 4., 5., 6.]);
        assert_eq!(models.len(), 1);
        assert_eq!(
            lookup(key(types::MODL, id), &models, |_| panic!()),
            expected
        );
        assert_eq!(
            lookup(key(types::OBJD, 1), &models, |product| {
                assert_eq!(product.group, 0x8800_0000);
                match product.instance {
                    1 => Some((None, Some(key(types::OBJD, 2)))),
                    2 => Some((Some(key(types::VPXY, id)), None)),
                    _ => None,
                }
            }),
            expected
        );
        assert!(lookup(key(types::OBJD, 1), &models, |p| Some((None, Some(p)))).is_none());
        for value in ["(0,0,0,1,2)", "(0,0,NaN,1,2,3)", "(0,0,0,1,2,3,4)"] {
            assert!(coordinates(value).is_none());
        }
    }

    proptest::proptest! {
        #[test]
        fn truncated_or_invalid_sections_never_panic(bytes in proptest::collection::vec(proptest::prelude::any::<u8>(), 0..512)) {
            read_cameras(&mut Models::new(), &bytes);
        }
    }
}
