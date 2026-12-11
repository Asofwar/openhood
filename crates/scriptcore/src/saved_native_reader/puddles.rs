//! Rain puddle natives over the mounted save.

use std::{ffi::c_void, sync::OnceLock};

use oh_dbpf::Tgi;

use super::READERS;
use crate::rain_puddles::{self, Noise};

/// The puddle noise map of the installed game, loaded once.
fn noise() -> Option<&'static Noise> {
    static NOISE: OnceLock<Option<Noise>> = OnceLock::new();
    NOISE
        .get_or_init(|| {
            let vfs = crate::resources::player_vfs().ok()?;
            let resource = vfs.get(&Tgi {
                type_id: rain_puddles::NOISE_TYPE,
                group: rain_puddles::NOISE_GROUP,
                instance: rain_puddles::NOISE_INSTANCE,
            })?;
            let bytes = vfs.read(&resource).ok()?;
            let texture = oh_formats::texture::parse(&bytes).ok()?;
            let (width, height) = texture.mips().first()?.dimensions();
            if width != height {
                return None;
            }
            let rgba = texture.to_rgba8(0).ok()?;
            Noise::new(
                width as usize,
                rgba.chunks_exact(4).map(|texel| texel[0]).collect(),
            )
        })
        .as_ref()
}

/// Wetness of the weather set, clamped to 0..1.
fn wetness() -> f32 {
    crate::weather::with(|settings| settings.values()[crate::weather::index::WETNESS]).clamp(0., 1.)
}

fn lot(lot_id: u64) -> Option<crate::save_handles::PuddleLot> {
    let sea_level = {
        let readers = READERS.lock().ok()?;
        let reader = readers.active.as_ref()?;
        if !reader.lot_ids.contains(&lot_id) {
            return None;
        }
        reader
            .routing
            .as_ref()
            .and_then(|routing| routing.sea_level)
    };
    let package = crate::save_resource_scope::active_package().ok()??;
    crate::save_handles::puddle_lot(package, lot_id, sea_level)
        .ok()
        .flatten()
}

/// `World_HasAnyValidRainPuddlesOnLotImpl`: the weather is wet enough and
/// the lot can hold puddles at all (any saved lot but a diving lot).
pub(crate) fn has_rain_puddles(lot_id: u64) -> i8 {
    i8::from(wetness() >= rain_puddles::THRESHOLD && lot(lot_id).is_some())
}

/// World positions of the puddles on a lot as a count-prefixed float
/// buffer of x, y, z triples, or null when there are none.
fn puddles(lot_id: u64) -> *mut c_void {
    let wet = wetness();
    if wet < rain_puddles::THRESHOLD {
        return std::ptr::null_mut();
    }
    let (Some(lot), Some(noise)) = (lot(lot_id), noise()) else {
        return std::ptr::null_mut();
    };
    let parts = rain_puddles::admissible_parts(&lot, noise);
    let positions = rain_puddles::puddles(&lot, noise, &parts, wet);
    let bits: Vec<u32> = positions.iter().flatten().map(|v| v.to_bits()).collect();
    crate::slots::allocate_words(&bits).unwrap_or(std::ptr::null_mut())
}

/// Bridge for the managed `World_GetRainPuddlesOnLotImpl` wrapper, which
/// replaces its array argument only when puddles were found.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_world_rain_puddles(lot_id: u64) -> *mut c_void {
    puddles(lot_id)
}
