//! Rain puddle natives over the mounted save.

use std::{ffi::c_void, sync::OnceLock};

use oh_dbpf::Tgi;

use super::READERS;
use crate::{
    rain_puddles::{self, Noise, Part, PuddleLot as _},
    route_plan::Unsupported,
};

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

/// Only the rain feature has a world-position implementation. Its quarter
/// comes from the position, independently of the supplied coverage mask.
pub(crate) fn world_feature(position: [f32; 3], flags: i32, _mask: u16) -> i8 {
    if flags != 4 || crate::resources::installed_product_flags() & 0x8000 == 0 {
        return 0;
    }
    let wet = wetness();
    if !reaches_threshold(255., wet) {
        return 0;
    }
    noise()
        .ok_or(Unsupported)
        .and_then(|noise| rain_at(position, noise, wet))
        .map(i8::from)
        .unwrap_or_else(|_| {
            super::record_unimplemented("World_HasFloorFeaturesWorldPosImpl");
            0
        })
}

pub(super) fn rain_at(position: [f32; 3], noise: &Noise, wet: f32) -> Result<bool, Unsupported> {
    if !wet_at(noise, position, wet) {
        return Ok(false);
    }
    let package = crate::save_resource_scope::active_package().map_err(|_| Unsupported)?;
    let readers = READERS.lock().map_err(|_| Unsupported)?;
    let Some(reader) = readers.active.as_ref() else {
        return Ok(false);
    };
    let package = package.ok_or(Unsupported)?;
    let routing = reader.routing.as_ref().ok_or(Unsupported)?;
    super::lot_queries::with_world(reader, Some(&package), |world| {
        let [x, y, z] = position;
        let below_sea = routing.sea_level.is_some_and(|sea| sea > y);
        let Some(lot) = world.rain_lot([x, z]) else {
            return Ok(!below_sea && routing.terrain.normal(x, z)?[1] >= 0.98);
        };
        let local = lot.local(position);
        if !lot.contains(local) || lot.special || (lot.submerged && below_sea) {
            return Ok(false);
        }
        let rain = crate::save_handles::puddle_lot(package.clone(), lot.id, routing.sea_level)
            .map_err(|_| Unsupported)?
            .ok_or(Unsupported)?;
        let part = Part::at([local.x, local.z], lot.floor_level_checked(local, true)?);
        if rain.room(part) != Some(0) {
            return Ok(false);
        }
        let actual = Part {
            level: lot.floor_level(local)?,
            ..part
        };
        Ok(rain_puddles::admits(&rain, noise, actual))
    })
}

fn wet_at(noise: &Noise, [x, _, z]: [f32; 3], wet: f32) -> bool {
    reaches_threshold(noise.sample(x, z), wet)
}

// Multiplication by the reciprocal can round up even when wetness alone
// is one float below the threshold.
fn reaches_threshold(sample: f32, wet: f32) -> bool {
    wet * sample * (1. / 255.) >= rain_puddles::THRESHOLD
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn point_noise_uses_the_original_world_position_and_inclusive_threshold() {
        let noise = Noise::new(2, vec![255, 0, 0, 0]).unwrap();
        let threshold = rain_puddles::THRESHOLD.to_bits();
        assert!(reaches_threshold(255., f32::from_bits(threshold - 1)));
        assert!(!reaches_threshold(255., f32::from_bits(threshold - 2)));
        assert!(wet_at(&noise, [64., 9., 64.], 0.1));
        assert!(!wet_at(&noise, [65., 9., 64.], 0.1));
        assert!(wet_at(&noise, [65., 9., 64.], 0.11));
        assert!(!wet_at(&noise, [192., 9., 64.], 1.));
        for flags in [0, 1, 2, 5, 6] {
            assert_eq!(world_feature([64., 0., 64.], flags, u16::MAX), 0);
        }
    }
}
