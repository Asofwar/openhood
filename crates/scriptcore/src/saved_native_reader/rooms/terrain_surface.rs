//! Material index at a world position. Only the immutable inputs live in
//! the reader cache. Water, puddles and terrain contours remain live queries.

use std::collections::{hash_map::Entry, HashMap};

use anyhow::{anyhow, Context, Result};
use oh_dbpf::Package;

use super::{features, finishes::Palette, surface, Lot, Reader, READERS};
use crate::{
    rain_puddles::Part,
    route_search::{
        height::terrain::surface::brush_surface, radial::RadialWorld, world_lot::LotPoint,
    },
    saved_native_reader::{lot_queries::with_world, record_unimplemented, sound_objects},
};

pub(crate) mod field;
mod outline;
mod paint;
#[cfg(test)]
mod tests;

pub(super) const PUDDLE: u32 = 38;

#[derive(Default)]
pub(in crate::saved_native_reader) struct Cache {
    palettes: HashMap<u64, Palette>,
    paint: HashMap<u64, paint::Paint>,
    /// The commonest ground of lots saved without their contours.
    grounds: HashMap<u64, u32>,
}

#[derive(PartialEq)]
pub(super) enum Layers {
    /// Water and puddles over the material map of the world.
    World,
    Ground,
    All,
    Finish,
    Paint,
}

/// Placement uses two different material lookups. An individual lot
/// polygon sees paint without the world fallback. The final check samples
/// ground level, regardless of the proposed height or the selected floor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::saved_native_reader) enum Filter {
    DryGround,
    Terrain,
    Carpet,
}

impl Filter {
    pub(in crate::saved_native_reader) fn from_options(options: u32) -> Option<Self> {
        if options & 0x800 != 0 {
            Some(Self::DryGround)
        } else if options & 0x1000 != 0 {
            Some(Self::Terrain)
        } else if options & 0x2_0000 != 0 {
            Some(Self::Carpet)
        } else {
            None
        }
    }

    fn accepts(self, index: u32, world: Option<i32>) -> Option<bool> {
        Some(match self {
            Self::DryGround if index == 0 => world? != 0x0859_db48,
            Self::DryGround => matches!(index, 12 | 13),
            Self::Terrain => matches!(index, 0 | 7 | 8 | 12 | 13 | 22 | 23),
            Self::Carpet => index == 6,
        })
    }

    pub(in crate::saved_native_reader) fn allows(
        self,
        reader: &Reader,
        package: &Package,
        position: [f32; 3],
        polygon: bool,
    ) -> Result<bool> {
        let [x, _, z] = position;
        let carpet = self == Self::Carpet;
        let index = if polygon {
            let part = with_world(reader, Some(package), |world| {
                let Some(lot) = world.lot_containing(x, z)? else {
                    return Ok(None);
                };
                let p = lot.local(position);
                let level = lot.floor_level(p)?;
                if !carpet && lot.wet_floor(p, level)? {
                    return Ok(Some(Hit::Material(37)));
                }
                Ok(Some(Hit::Lot(
                    lot.id,
                    Part::at([p.x, p.z], i32::from(level as i8)),
                )))
            })
            .ok()
            .context("invalid placement level")?;
            match part {
                None => return Ok(true),
                Some(Hit::Material(material)) => material,
                Some(Hit::Lot(id, part)) => {
                    lot_surface(reader, package, id, part, self.lot_layers())?
                }
            }
        } else {
            resolve(
                reader,
                package,
                [x, z],
                0,
                if carpet {
                    Layers::Finish
                } else {
                    Layers::Ground
                },
            )?
        };
        self.judge(index)
    }

    /// Judges the centre of a tile, as the lot search does. The point must not
    /// come from a world position: the centre lies on both diagonals of the
    /// tile, and the rounding of a turned lot moves it to another sector.
    pub(in crate::saved_native_reader) fn allows_tile(
        self,
        reader: &Reader,
        package: &Package,
        id: u64,
        tile: [i32; 2],
        level: i32,
    ) -> Result<bool> {
        let [x, z] = tile.map(|v| v as f32 + 0.5);
        let wet = self != Self::Carpet
            && with_world(reader, Some(package), |world| {
                let lot = world.lot(id).ok_or(crate::route_plan::Unsupported)?;
                lot.wet_floor(LotPoint { x, y: 0., z }, level)
            })
            .ok()
            .context("invalid placement level")?;
        let index = if wet {
            37
        } else {
            let part = Part::at([x, z], i32::from(level as i8));
            lot_surface(reader, package, id, part, self.lot_layers())?
        };
        self.judge(index)
    }

    fn lot_layers(self) -> Layers {
        if self == Self::Carpet {
            Layers::Finish
        } else {
            Layers::Paint
        }
    }

    fn judge(self, index: u32) -> Result<bool> {
        let world = crate::save_resource_scope::world_identity().map(|w| w.name);
        self.accepts(index, world)
            .context("missing world identity for default ground")
    }
}

pub(crate) fn index(x: f32, z: f32, level: i32) -> i32 {
    let read = || -> Result<u32> {
        let package = crate::save_resource_scope::active_package()?;
        let mut readers = READERS
            .lock()
            .map_err(|_| anyhow!("saved reader lock poisoned"))?;
        let Some(reader) = readers.active.as_mut() else {
            return Ok(0);
        };
        let package = package.as_deref().context("missing mounted world")?;
        resolve(reader, package, [x, z], level, Layers::All)
    };
    read().unwrap_or_else(|error| {
        if crate::saved_native_reader::sacs::query_trace() {
            eprintln!("SURFACE_FAIL x={x} z={z} level={level} check={error:#}");
        }
        record_unimplemented("World_GetTerrainSurfaceTypeImpl");
        0
    }) as i32
}

enum Hit {
    Material(u32),
    Lot(u64, Part),
}

pub(super) fn resolve(
    reader: &Reader,
    package: &Package,
    [x, z]: [f32; 2],
    level: i32,
    layers: Layers,
) -> Result<u32> {
    let routing = reader.routing.as_ref().context("missing terrain")?;
    let hit = with_world(reader, Some(package), |world| {
        if let Some(lot) = world.lot_containing(x, z)? {
            let local = lot.local([x, 0., z]);
            if layers != Layers::Finish && lot.wet_floor(local, level)? {
                return Ok(Hit::Material(37));
            }
            // The water test uses the full level. The tile API keeps one signed byte.
            let part = Part::at([local.x, local.z], i32::from(level as i8));
            return Ok(Hit::Lot(lot.id, part));
        }
        if layers == Layers::Finish {
            return Ok(Hit::Material(0));
        }
        if let Some(roads) = &routing.roads {
            if roads.on_road([x, z]) {
                return Ok(Hit::Material(31));
            }
            if roads.on_sidewalk([x, z], false) {
                return Ok(Hit::Material(32));
            }
            if roads.on_sidewalk([x, z], true) {
                return Ok(Hit::Material(10));
            }
        }
        // Compare the vertical collision hit, without lots or bridge decks.
        let ground = world.ground_sample([x, z], 0, false, false, false)?;
        Ok(Hit::Material(if world.water_height() >= ground {
            35
        } else {
            0
        }))
    })
    .ok()
    .context("invalid surface geometry")?;
    let index = match hit {
        Hit::Material(index) => index,
        Hit::Lot(id, part) => lot_surface(reader, package, id, part, layers)?,
    };
    if index == 0 && level == 0 {
        return reader
            .routing
            .as_ref()
            .context("missing terrain")?
            .terrain
            .surface_at([x, z])
            .ok()
            .context("invalid world material grid");
    }
    Ok(index)
}

/// The material index off lots, or on one at the ground level.
pub(in crate::saved_native_reader) fn ground(
    reader: &Reader,
    package: &Package,
    point: [f32; 2],
) -> Result<u32> {
    resolve(reader, package, point, 0, Layers::Ground)
}

/// The material index of a part of a lot under finish and paint. Unlike
/// [`ground`], it does not go on to the material map of the world.
pub(in crate::saved_native_reader) fn lot_ground(
    reader: &Reader,
    package: &Package,
    id: u64,
    part: Part,
) -> Result<u32> {
    lot_surface(reader, package, id, part, Layers::Ground)
}

/// The material name of a sector with this finish, empty if its product has
/// none or is unknown. `None` for a sector without a product.
pub(in crate::saved_native_reader) fn finish_name(
    reader: &Reader,
    package: &Package,
    id: u64,
    part: Part,
    layer: Option<u32>,
    finish: u16,
) -> Result<Option<String>> {
    let sector = part.sector.trailing_zeros() as usize;
    let swapped =
        layer.and_then(|layer| crate::design::swap::floor_finish(id, layer, part.tile, sector));
    if let Some((product, pattern)) = swapped {
        if product.type_id == 0 {
            return Ok(None);
        }
        if let Some(name) = pattern.and_then(sound_objects::pattern) {
            return Ok(Some(name));
        }
        let entry = super::finishes::catalog(&Lot::read(package, id)?, product)?;
        return Ok(Some(entry.map(|p| p.material).unwrap_or_default()));
    }
    if finish == 0 {
        return Ok(None);
    }
    let mut surfaces = reader.terrain_surfaces.borrow_mut();
    let palette = surfaces.palettes.entry(id).or_default();
    palette.step_material(package, id, finish)
}

/// A puddle somebody has left on the tile.
pub(in crate::saved_native_reader) fn has_puddle(
    reader: &Reader,
    package: &Package,
    id: u64,
    part: Part,
) -> Result<bool> {
    let [x, z] = part.tile;
    features::holds(reader, package, id, [x, z, part.level], 1, u16::MAX)
}

fn lot_surface(
    reader: &Reader,
    package: &Package,
    id: u64,
    part: Part,
    layers: Layers,
) -> Result<u32> {
    if layers != Layers::Finish && has_puddle(reader, package, id, part)? {
        return Ok(PUDDLE);
    }
    match layers {
        Layers::World => return Ok(0),
        Layers::Finish => return finish(reader, package, id, part),
        Layers::All => {
            let material = finish(reader, package, id, part)?;
            if material != 0 {
                return Ok(material);
            }
        }
        Layers::Ground | Layers::Paint => {}
    }
    if matches!(layers, Layers::All | Layers::Paint) {
        let material = painted(reader, package, id, part)?;
        if material != 0 {
            return Ok(material);
        }
    }
    surface::contour(reader, package, id, part)
}

/// The material of the floor laid on a part, or zero.
fn finish(reader: &Reader, package: &Package, id: u64, part: Part) -> Result<u32> {
    let finish = with_world(reader, Some(package), |world| {
        let lot = world.lot(id).ok_or(crate::route_plan::Unsupported)?;
        if lot.layer(part.level).is_none() {
            return Ok(0);
        }
        lot.floor_finish(part.tile, part.level, part.sector.trailing_zeros() as usize)
    })
    .ok()
    .context("invalid floor finish grid")?;
    if finish == 0 {
        return Ok(0);
    }
    let mut surfaces = reader.terrain_surfaces.borrow_mut();
    let palette = surfaces.palettes.entry(id).or_default();
    palette.mounted_surface(package, id, finish)
}

/// The material of the paint on a part, or zero.
fn painted(reader: &Reader, package: &Package, id: u64, part: Part) -> Result<u32> {
    let mut surfaces = reader.terrain_surfaces.borrow_mut();
    let paint = match surfaces.paint.entry(id) {
        Entry::Occupied(entry) => entry.into_mut(),
        Entry::Vacant(entry) => entry.insert(paint::Paint::read(&Lot::read(package, id)?)?),
    };
    paint.texture(part)?.map_or(Ok(0), brush_surface)
}
