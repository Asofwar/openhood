//! World-space extents used to place a map tag on an object or a lot.

use super::{
    display_pose, record_unimplemented_in, sight, transform_rows, Reader, VisualBinding, READERS,
};
use anyhow::{anyhow, ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::lot::ModelBounds;
use std::{borrow::Cow, cell::RefCell, collections::HashMap, ffi::c_void};

pub(super) mod lots;
#[cfg(test)]
#[allow(unsafe_code)]
mod tests;

type Point = [f32; 3];
pub(super) type Bounds = [Point; 2];

/// Rebuild the axis-aligned box after a change of frame. Under rotation
/// different corners supply the minimum and maximum of each axis.
pub(super) fn transformed(bounds: Bounds, mut place: impl FnMut(Point) -> Point) -> Bounds {
    let mut result = [[f32::MAX; 3], [f32::MIN; 3]];
    for corner in 0..8 {
        let local = std::array::from_fn(|i| bounds[corner >> i & 1][i]);
        for (i, value) in place(local).into_iter().enumerate() {
            result[0][i] = result[0][i].min(value);
            result[1][i] = result[1][i].max(value);
        }
    }
    result
}

/// A failed initial lookup leaves the component's original box in place.
/// Existing records that we cannot decode must remain distinguishable.
fn unresolved_proxy(vfs: &oh_vfs::Vfs, key: Tgi) -> Result<Bounds> {
    ensure!(
        !vfs.iter_type(key.type_id)
            .any(|entry| entry.tgi().instance == key.instance),
        "unreadable model bounds {key}"
    );
    Ok(sight::INITIAL_MODEL_BOUNDS)
}

pub(super) fn model_bounds(key: Option<Tgi>) -> Result<Bounds> {
    let Some(key) = key.filter(|key| key.instance != 0) else {
        return Ok(sight::INITIAL_MODEL_BOUNDS);
    };
    // A direct model key and its visual proxy share the group and instance.
    let proxy = Tgi {
        type_id: oh_formats::types::VPXY,
        ..key
    };
    if let Some(saved) = crate::save_resource_scope::with_resource(&proxy, |bytes| {
        Ok(oh_formats::objd::parse_vpxy_bounds(bytes)?)
    })? {
        return Ok(saved);
    }
    if let Some(bounds) = sight::bridge::model_bounds(proxy) {
        return Ok(bounds);
    }
    unresolved_proxy(crate::resources::player_vfs()?, proxy)
}

/// The Model state that comes with the box of a model.
pub(super) fn model_state(key: Option<Tgi>) -> u8 {
    let proxy = key.map(|key| Tgi {
        type_id: oh_formats::types::VPXY,
        ..key
    });
    proxy
        .and_then(|key| crate::object_factory::saved_or_catalog(key).ok()?)
        .and_then(|data| oh_formats::objd::parse_vpxy_model_state(&data).ok())
        .unwrap_or_default()
}

/// On scene entry the model only reloads the proxy if its state requests
/// it or the catalog was refreshed. A missing proxy keeps the saved box, and
/// so does a product that no package has.
fn restored_bounds(
    saved: ModelBounds,
    binding: Option<VisualBinding>,
    model: Option<Tgi>,
    catalog: impl FnOnce() -> Result<Option<Tgi>>,
    load: impl FnOnce(Tgi) -> Result<Option<Bounds>>,
) -> Result<Bounds> {
    let key = match binding {
        Some(VisualBinding::Unresolved) => return Err(anyhow!("ambiguous model signatures")),
        Some(VisualBinding::RefreshPrimary) => catalog()?,
        _ if saved.proxy_state == u8::MAX => model,
        _ => None,
    };
    let Some(key) = key.filter(|key| key.type_id != 0) else {
        return Ok(saved.corners);
    };
    let proxy = Tgi {
        type_id: oh_formats::types::VPXY,
        ..key
    };
    Ok(load(proxy)?.unwrap_or(saved.corners))
}

fn bounds(reader: &mut Reader, guid: u64) -> Result<Option<Bounds>> {
    let Some(object) = reader
        .world
        .handle_for_guid(guid)
        .and_then(|h| reader.world.get(h))
    else {
        if !reader.lot_ids.contains(&guid) {
            return Ok(None);
        }
        if let Some(&cached) = reader.map_tag_lots.get(&guid) {
            return Ok(Some(cached));
        }
        let package = crate::save_resource_scope::active_package()?.context("missing lot data")?;
        let sea = reader
            .routing
            .as_ref()
            .map(|world| world.sea_level.unwrap_or(-100.));
        let result = lots::bounds(&package, guid, sea)?;
        reader.map_tag_lots.insert(guid, result);
        return Ok(Some(result));
    };
    if !object.spatial.model {
        return Ok(None);
    }
    let Some(pose) = display_pose(reader, guid).map_err(|()| anyhow!("missing display pose"))?
    else {
        return Ok(None);
    };
    let model = local_bounds(reader, object)?;
    let [x_axis, y_axis, z_axis, origin] = transform_rows(pose);
    let mut result = transformed(model, |[x, y, z]| {
        std::array::from_fn(|i| x * x_axis[i] + y * y_axis[i] + z * z_axis[i] + origin[i])
    });
    if object.spatial.sim {
        result[1][1] += 1.;
    }
    Ok(Some(result))
}

/// Results by resource key. `None` for a resource that cannot be decoded.
type Remembered<T> = RefCell<HashMap<Tgi, Option<T>>>;

/// What the boxes of refreshed objects were read from. The scene queries
/// measure these objects as often as the others.
#[derive(Default)]
pub(super) struct RefreshedBoxes {
    proxies: Remembered<Option<Tgi>>,
    bounds: Remembered<Option<Bounds>>,
}

type Lookup<'a> = dyn FnMut(Tgi) -> Result<Option<Cow<'static, [u8]>>> + 'a;

/// A failed read is not kept, so a later query tries again.
fn remember<T: Copy>(
    cache: &Remembered<T>,
    key: Tgi,
    lookup: &mut Lookup<'_>,
    read: impl FnOnce(&mut Lookup<'_>) -> Result<T>,
) -> Result<T> {
    if let Some(&known) = cache.borrow().get(&key) {
        return known.with_context(|| format!("unreadable model resource {key}"));
    }
    let mut unread = false;
    let result = read(&mut |key| lookup(key).inspect_err(|_| unread = true));
    if !unread {
        let known = result.as_ref().ok().copied();
        cache.borrow_mut().insert(key, known);
    }
    result
}

/// The proxy the catalog gives a refreshed object, `None` when no package has
/// its product.
fn refreshed_proxy(catalog: Tgi, mut read: &mut Lookup<'_>) -> Result<Option<Tgi>> {
    if read(catalog)?.is_none() {
        return Ok(None);
    }
    crate::time_controller::catalog_proxy(catalog, &mut read).map(Some)
}

/// The box the scene queries measure an object by.
#[cfg(test)]
pub(crate) fn measured_box(guid: u64) -> Option<Bounds> {
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref()?;
    let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
    sight::bridge::object_bounds(reader, object).ok()?
}

/// The Model component's current box before any world or display transform.
pub(crate) fn local_bounds(
    reader: &Reader,
    object: &oh_world::native_objects::NativeObjectState,
) -> Result<Bounds> {
    let guid = object.guid;
    // A placement carries its own local box, even for a Sim without a
    // model resource. Replacing the model can supply a new box later.
    let model = match reader.world.saved_model_bounds(guid) {
        Some(saved) => restored_bounds(
            saved,
            reader.visual_bindings.get(&guid).copied(),
            reader.world.saved_model_source(guid),
            || {
                let catalog = object.catalog.context("missing primary catalog")?;
                remember(
                    &reader.refreshed_boxes.proxies,
                    catalog,
                    &mut crate::object_factory::saved_or_catalog,
                    |read| refreshed_proxy(catalog, read),
                )
            },
            |key| {
                remember(
                    &reader.refreshed_boxes.bounds,
                    key,
                    &mut crate::object_factory::saved_or_catalog,
                    |read| {
                        let data = read(key)?;
                        let bounds = data.as_deref().map(oh_formats::objd::parse_vpxy_bounds);
                        Ok(bounds.transpose()?)
                    },
                )
            },
        )?,
        None => {
            // A Sim's component never takes the model its catalog names.
            let catalog = object.visual.filter(|_| !object.spatial.sim);
            model_bounds(reader.world.model_bounds_source(guid).or(catalog))?
        }
    };
    ensure!(
        model.iter().flatten().all(|value| value.is_finite()),
        "non-finite model bounds"
    );
    Ok(model)
}

/// Return the Model component's local corners. The object query needs
/// neither a Transform nor the map tag's extra headroom above a Sim.
pub(crate) fn object_box(guid: u64) -> [u8; 24] {
    let Ok(mut readers) = READERS.lock() else {
        return [0; 24];
    };
    let Some(reader) = readers.active.as_mut() else {
        return [0; 24];
    };
    let world = &reader.world;
    let Some(object) = world
        .handle_for_guid(guid)
        .and_then(|h| world.get(h))
        .filter(|o| o.spatial.model)
    else {
        return [0; 24];
    };
    let corners = match local_bounds(reader, object) {
        Ok(bounds) => bounds,
        Err(error) => {
            eprintln!("Local bounds of {guid:#018x}: {error:#}");
            record_unimplemented_in(reader, "Objects_GetBoundingBox");
            return [0; 24];
        }
    };
    let mut output = [0; 24];
    for (bytes, value) in output
        .chunks_exact_mut(4)
        .zip(corners.into_iter().flatten())
    {
        bytes.copy_from_slice(&value.to_le_bytes());
    }
    output
}

/// Fill both corners in world coordinates only when the target has bounds.
///
/// # Safety
/// Each non-null pointer must be writable for three consecutive floats.
#[allow(unsafe_code)]
pub(crate) unsafe fn info(guid: u64, lower: *mut c_void, upper: *mut c_void) -> i8 {
    if lower.is_null() || upper.is_null() {
        return 0;
    }
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    let [min, max] = match bounds(reader, guid) {
        Ok(Some(result)) => result,
        Ok(None) => return 0,
        Err(error) => {
            eprintln!("Map tag {guid:#018x}: {error:#}");
            record_unimplemented_in(reader, "UIManager_GetMapTagInfoImpl");
            return 0;
        }
    };
    // SAFETY: the caller supplies two writable Vector3 outputs.
    unsafe {
        lower.cast::<Point>().write_unaligned(min);
        upper.cast::<Point>().write_unaligned(max);
    }
    1
}
