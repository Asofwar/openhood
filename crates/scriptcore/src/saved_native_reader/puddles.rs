//! Rain puddle natives over the mounted save.

use std::{
    collections::HashMap,
    ffi::c_void,
    sync::{Arc, Mutex, OnceLock, PoisonError, Weak},
};

use anyhow::Context;
use oh_dbpf::{Package, Tgi};

use super::{snow, READERS};
use crate::{
    rain_puddles::{self, Drained, Noise, Part, PuddleLot as _},
    route_plan::Unsupported,
    route_search::world_lot::LotView,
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
    if flags != 4 {
        return 0;
    }
    lies_at(position).map(i8::from).unwrap_or_else(|_| {
        super::record_unimplemented("World_HasFloorFeaturesWorldPosImpl");
        0
    })
}

/// Whether rain has left a puddle at a world point, on a lot or not.
pub(super) fn lies_at(position: [f32; 3]) -> Result<bool, Unsupported> {
    if crate::resources::installed_product_flags() & 0x8000 == 0 {
        return Ok(false);
    }
    let wet = wetness();
    if !reaches_threshold(255., wet) {
        return Ok(false);
    }
    rain_at(position, noise().ok_or(Unsupported)?, wet)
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
        let mut rain = crate::save_handles::puddle_lot(package.clone(), lot.id, routing.sea_level)
            .map_err(|_| Unsupported)?
            .ok_or(Unsupported)?;
        rain.set_greenhouse(snow::greenhouse_center(reader, lot.id));
        let part = Part::at([local.x, local.z], lot.floor_level_checked(local, true)?);
        if rain.room(part) != Some(0) {
            return Ok(false);
        }
        let actual = Part {
            level: lot.floor_level(local)?,
            ..part
        };
        let drained = drained(&package, lot.id, &rain, noise);
        Ok(rain_puddles::admits(&rain, noise, &drained, actual))
    })
}

/// The dried puddles of a lot, kept while the save package is the same:
/// every edit of a lot installs a new one.
fn drained(
    package: &Arc<Package>,
    id: u64,
    lot: &crate::save_handles::PuddleLot,
    noise: &Noise,
) -> Arc<Drained> {
    type Lots = HashMap<u64, Arc<Drained>>;
    static KEPT: Mutex<Option<(Weak<Package>, Lots)>> = Mutex::new(None);
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    if !kept
        .as_ref()
        .is_some_and(|(of, _)| of.as_ptr() == Arc::as_ptr(package))
    {
        *kept = None;
    }
    let (_, lots) = kept.get_or_insert_with(|| (Arc::downgrade(package), Lots::new()));
    lots.entry(id)
        .or_insert_with(|| Arc::new(Drained::new(lot, noise)))
        .clone()
}

fn wet_at(noise: &Noise, [x, _, z]: [f32; 3], wet: f32) -> bool {
    reaches_threshold(noise.sample(x, z), wet)
}

// Multiplication by the reciprocal can round up even when wetness alone
// is one float below the threshold.
fn reaches_threshold(sample: f32, wet: f32) -> bool {
    wet * sample * (1. / 255.) >= rain_puddles::THRESHOLD
}

/// Keep the two lot views on the same resource snapshot throughout a scan.
pub(super) struct TileRain<'a> {
    lot: LotView,
    rain: crate::save_handles::PuddleLot,
    noise: &'a Noise,
    drained: Arc<Drained>,
    wet: f32,
}

impl TileRain<'static> {
    pub(super) fn mounted(
        package: &std::sync::Arc<Package>,
        id: u64,
        sea: Option<f32>,
        greenhouse: Option<[f32; 3]>,
    ) -> anyhow::Result<Option<Self>> {
        let wet = wetness();
        if crate::resources::installed_product_flags() & 0x8000 == 0
            || !reaches_threshold(255., wet)
        {
            return Ok(None);
        }
        let Some(mut rain) = crate::save_handles::puddle_lot(package.clone(), id, sea)? else {
            return Ok(None);
        };
        rain.set_greenhouse(greenhouse);
        let noise = noise().context("missing rain noise")?;
        Ok(Some(Self {
            lot: LotView::read(package, id).context("missing rain lot")?,
            drained: drained(package, id, &rain, noise),
            rain,
            noise,
            wet,
        }))
    }
}

impl TileRain<'_> {
    /// Tile enumeration samples the lattice corner at world height zero.
    /// Reproject it through the named lot, including rounding at rotated
    /// boundaries. The resulting floor can differ from the enumerated one.
    pub(super) fn at_corner(&self, tile: [i32; 2]) -> anyhow::Result<bool> {
        let [x, z] = self.lot.world_xz(tile.map(|v| v as f32));
        let position = [x, 0., z];
        if !wet_at(self.noise, position, self.wet)
            || (self.lot.submerged && self.rain.sea_level().is_some_and(|sea| sea > 0.))
        {
            return Ok(false);
        }
        let local = self.lot.local(position);
        let level = self
            .lot
            .floor_level(local)
            .ok()
            .context("missing rain floor")?;
        let part = Part::at([local.x, local.z], level);
        Ok(rain_puddles::admits(
            &self.rain,
            self.noise,
            &self.drained,
            part,
        ))
    }
}

fn lot(lot_id: u64) -> Option<(Arc<Package>, crate::save_handles::PuddleLot)> {
    let (sea_level, greenhouse) = {
        let readers = READERS.lock().ok()?;
        let reader = readers.active.as_ref()?;
        if !reader.lot_ids.contains(&lot_id) {
            return None;
        }
        let routing = reader.routing.as_ref();
        (
            routing.and_then(|routing| routing.sea_level),
            snow::greenhouse_center(reader, lot_id),
        )
    };
    let package = crate::save_resource_scope::active_package().ok()??;
    let mut lot = crate::save_handles::puddle_lot(package.clone(), lot_id, sea_level).ok()??;
    lot.set_greenhouse(greenhouse);
    Some((package, lot))
}

/// `World_HasAnyValidRainPuddlesOnLotImpl`: the weather is wet enough and
/// the lot can hold puddles at all (any saved lot but a diving lot).
pub(crate) fn has_rain_puddles(lot_id: u64) -> i8 {
    i8::from(wetness() >= rain_puddles::THRESHOLD && lot(lot_id).is_some())
}

/// Both import paths consume the same world-space points.
fn positions(lot_id: u64) -> Option<Vec<[f32; 3]>> {
    let wet = wetness();
    if wet < rain_puddles::THRESHOLD {
        return None;
    }
    let (package, lot) = lot(lot_id)?;
    let noise = noise()?;
    let drained = drained(&package, lot_id, &lot, noise);
    let parts = rain_puddles::admissible_parts(&lot, noise, &drained);
    let positions = rain_puddles::puddles(&lot, noise, &parts, wet);
    (!positions.is_empty()).then_some(positions)
}

/// Return only the float elements, without the bridge's word-count prefix.
pub(crate) fn coordinates(lot_id: u64) -> Option<Vec<f32>> {
    Some(positions(lot_id)?.into_iter().flatten().collect())
}

/// Bridge for the managed `World_GetRainPuddlesOnLotImpl` wrapper, which
/// replaces its array argument only when puddles were found.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_world_rain_puddles(lot_id: u64) -> *mut c_void {
    let Some(positions) = positions(lot_id) else {
        return std::ptr::null_mut();
    };
    let bits: Vec<u32> = positions.iter().flatten().map(|v| v.to_bits()).collect();
    crate::slots::allocate_words(&bits).unwrap_or(std::ptr::null_mut())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rain_corner_uses_world_zero_to_select_the_floor_and_check_the_sea() -> anyhow::Result<()> {
        use crate::route_search::world_lot::tests::lot_package;
        use oh_dbpf::PackageWriter;

        let id = 0x77;
        let base = lot_package(0., [0, 1]);
        let mut writer = PackageWriter::new();
        for entry in base.entries() {
            writer.add(entry.tgi, &base.read(entry)?, false)?;
        }
        let mut water: Vec<_> = [1u32, 3, 3]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        water.extend([0f32; 9].into_iter().flat_map(f32::to_le_bytes));
        writer.add(oh_formats::lot::floors::terrain_grid_key(id), &water, false)?;
        let package = std::sync::Arc::new(Package::from_bytes(writer.finish()?)?);
        let noise = Noise::new(1, vec![255]).unwrap();
        let mut tiles = TileRain {
            lot: LotView::read(&package, id).unwrap(),
            rain: crate::save_handles::puddle_lot(package, id, Some(2.))?.unwrap(),
            noise: &noise,
            drained: Default::default(),
            wet: 1.,
        };
        assert!(tiles.at_corner([1, 1])?);
        tiles.wet = 0.01;
        assert!(!tiles.at_corner([1, 1])?);
        tiles.wet = 1.;
        tiles.lot.submerged = true;
        assert!(!tiles.at_corner([1, 1])?);
        Ok(())
    }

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
