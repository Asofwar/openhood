//! Location fields for an ordinary object moved by a script on a loaded lot.

use super::read_lot_resource;
use crate::route_search::world_lot::{LotPoint, LotView};
use anyhow::{anyhow, ensure, Context, Result};
use oh_dbpf::Package;
use oh_formats::lot::rooms;
use oh_world::native_objects::NativeLocation;
use std::borrow::Cow;

/// The grids of one lot that place an object: its floors and two room maps.
pub(crate) struct RoomLocator<'a> {
    lot: LotView,
    dimensions: [u32; 3],
    /// Room membership uses definition 2. The enclosure bits instead follow
    /// definition 1 and the floors above the object.
    member: Cow<'a, [u8]>,
    enclosure: Cow<'a, [u8]>,
}

impl<'a> RoomLocator<'a> {
    pub(crate) fn read(package: &'a Package, lot_id: u64) -> Result<Self> {
        let lot = LotView::read(package, lot_id).context("missing lot description")?;
        let dimensions = lot
            .grid_dimensions()
            .map_err(|_| anyhow!("invalid lot size"))?;
        Ok(Self {
            lot,
            dimensions,
            member: read_lot_resource(package, rooms::location_key(lot_id))?,
            enclosure: read_lot_resource(package, rooms::definition_key(lot_id, 1))?,
        })
    }

    pub(crate) fn locate(
        &self,
        position: [f32; 3],
        mut location: NativeLocation,
    ) -> Result<(NativeLocation, i16)> {
        let lot = &self.lot;
        let (point, roof) = place_on_floor(lot, position, &mut location)?;
        if roof {
            return Ok((location, 0));
        }
        let (local, level) = ([location.x, location.z], location.level);
        let layer = lot.layer(level).context("object level outside lot")?;
        let room_at = |bytes| -> Result<(i16, i16)> {
            let grid = rooms::parse(bytes)?;
            ensure!(
                grid.dimensions() == self.dimensions,
                "room grid does not match lot"
            );
            let room = |index| grid.room(local, index).unwrap_or(0);
            Ok((room(layer), room(layer + 1)))
        };
        let room = room_at(&self.member)?.0;
        let (inside, above) = room_at(&self.enclosure)?;
        let highest = level
            .checked_add(i32::try_from(self.dimensions[2] - 1 - layer)?)
            .context("object level overflow")?;
        let enclosure = enclosure_bits(
            inside,
            above,
            level,
            highest,
            || {
                lot.in_pool(point, level)
                    .map_err(|_| anyhow!("invalid object pool"))
            },
            |floor| {
                lot.floor_present(point, floor)
                    .map_err(|_| anyhow!("invalid floor above object"))
            },
        )?;
        location.flags = (location.flags & !0x409) | enclosure;
        Ok((location, room))
    }
}

/// Writes the lot-local point and the floor under it. The flag of a roof
/// object keeps its level; the result is then true and it is in room 0.
fn place_on_floor(
    lot: &LotView,
    position: [f32; 3],
    location: &mut NativeLocation,
) -> Result<(LotPoint, bool)> {
    let point = lot.local(position);
    let local = [point.x, point.z];
    let roof = location.flags & 0x20 != 0;
    let level = if roof {
        location.level
    } else {
        lot.floor_level_checked(point, false)
            .map_err(|_| anyhow!("invalid object floor"))?
    };
    if [location.x, location.z] != local || location.level != level {
        location.flags &= !2;
    }
    [location.x, location.z] = local;
    location.level = level;
    Ok((point, roof))
}

/// The level whose floor lies under a world position on a saved lot. A plant
/// stands `planted` metres in the ground, so outside a pool the search starts
/// that much higher.
pub(super) fn floor_level_on_lot(
    package: &Package,
    lot_id: u64,
    position: [f32; 3],
    planted: Option<f32>,
) -> Option<i32> {
    let lot = LotView::read(package, lot_id)?;
    let mut point = lot.local(position);
    let level = lot.floor_level_checked(point, false).ok()?;
    let Some(planted) = planted else {
        return Some(level);
    };
    if lot.in_pool(point, level).ok()? {
        return Some(level);
    }
    point.y += planted;
    lot.floor_level_checked(point, false).ok()
}

pub(crate) fn object_location_on_lot(
    package: &Package,
    lot_id: u64,
    position: [f32; 3],
    mut location: NativeLocation,
) -> Result<(NativeLocation, i16)> {
    // A roof object needs no room grid.
    if location.flags & 0x20 != 0 {
        let lot = LotView::read(package, lot_id).context("missing lot description")?;
        place_on_floor(&lot, position, &mut location)?;
        return Ok((location, 0));
    }
    RoomLocator::read(package, lot_id)?.locate(position, location)
}

fn enclosure_bits(
    inside: i16,
    above: i16,
    level: i32,
    highest: i32,
    pool: impl FnOnce() -> Result<bool>,
    mut covered: impl FnMut(i32) -> Result<bool>,
) -> Result<u32> {
    if matches!(inside, 0 | -1) {
        return Ok(0);
    }
    let pool = pool()?;
    if pool && above == 0 {
        return Ok(0);
    }
    let basement = level < 0 && !pool;
    let top = if basement {
        if level < -1 {
            -1
        } else {
            0
        }
    } else {
        highest
    };
    for floor in level..top {
        if covered(floor + 1)? {
            return Ok(9);
        }
    }
    Ok(if basement { 9 } else { 8 })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lot has its upper floor three metres above the ground at 5.
    #[test]
    fn a_plant_is_on_the_floor_that_it_stands_in() {
        let package = crate::route_search::world_lot::tests::lot_package(0., [0; 2]);
        let level = |y, planted| floor_level_on_lot(&package, 0x77, [0.5, y, 0.5], planted);
        assert_eq!(level(8., None), Some(1));
        assert_eq!(level(7.81, None), Some(0));
        assert_eq!(level(7.81, Some(0.19)), Some(1));
        assert_eq!(level(7.81, Some(0.1)), Some(0));
    }

    #[test]
    fn room_enclosure_uses_the_surface_above_and_limits_basement_search() -> Result<()> {
        for outside in [0, -1] {
            assert_eq!(
                enclosure_bits(outside, 1, 0, 3, || unreachable!(), |_| unreachable!())?,
                0
            );
        }
        assert_eq!(
            enclosure_bits(4, 0, -1, 3, || Ok(true), |_| unreachable!())?,
            0
        );
        assert_eq!(enclosure_bits(4, 4, -1, 3, || Ok(true), |_| Ok(false))?, 8);
        let mut probes = Vec::new();
        assert_eq!(
            enclosure_bits(
                4,
                0,
                1,
                5,
                || Ok(false),
                |floor| {
                    probes.push(floor);
                    Ok(floor == 3)
                }
            )?,
            9
        );
        assert_eq!(probes, [2, 3]);
        probes.clear();
        assert_eq!(
            enclosure_bits(
                4,
                0,
                -3,
                5,
                || Ok(false),
                |floor| {
                    probes.push(floor);
                    Ok(false)
                }
            )?,
            9
        );
        assert_eq!(probes, [-2, -1]);
        assert!(enclosure_bits(4, 0, 0, 1, || Ok(false), |_| Err(anyhow!("grid"))).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "requires OPENHOOD_TEST_SAVE_WORLD"]
    fn saved_object_placement_handles_indoor_and_outdoor_tiles() -> Result<()> {
        let package = Package::open(
            std::env::var_os("OPENHOOD_TEST_SAVE_WORLD").context("missing save world")?,
        )?;
        let id = 0xae66_0050_4969_0af0;
        let lot = LotView::read(&package, id).context("missing active lot")?;
        let [width, depth, _] = lot.grid_dimensions().map_err(|_| anyhow!("dimensions"))?;
        let bytes = read_lot_resource(&package, rooms::definition_key(id, 2))?;
        let rooms = rooms::parse(&bytes)?;
        let ground = lot.layer(0).context("missing ground")?;
        let mut seen = [false; 2];
        for x in 0..width {
            for z in 0..depth {
                let point = [x as f32 + 0.5, z as f32 + 0.5];
                let room = rooms.room(point, ground).unwrap_or(0);
                let which = usize::from(room > 0);
                if seen[which] {
                    continue;
                }
                let position = lot
                    .world_tile_center([x as i32, z as i32], 0, |_| unreachable!())
                    .map_err(|_| anyhow!("center"))?;
                let old = NativeLocation {
                    flags: 0x12,
                    x: 0.,
                    z: 0.,
                    level: i32::MAX,
                };
                let (placed, actual) = object_location_on_lot(&package, id, position, old)?;
                if placed.level != 0 {
                    continue;
                }
                assert_eq!(actual, room);
                assert_eq!(placed.flags & 0x12, 0x10);
                assert!((placed.x - point[0]).abs() < 0.001 && (placed.z - point[1]).abs() < 0.001);
                seen[which] = true;
                if seen == [true; 2] {
                    return Ok(());
                }
            }
        }
        anyhow::bail!("missing sampled rooms: {seen:?}")
    }
}
