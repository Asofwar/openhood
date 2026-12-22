//! Doors, gates and flagged objects that keep snow off the ground.
//!
//! See `docs/scriptcore/WeatherControl.md`, section «Снег у предметов и дверей».

use super::super::super::{
    footprints::ObjectFootprint, placement::areas::sectors, rooms::changes::Placement, Reader,
};
use crate::{
    footprints::{self, FootprintState},
    rain_puddles::part_centre,
    route_search::world_lot::LotView,
    save_handles::rotate_door_segment,
    special_lot_placement::CatalogPlacement,
};
use oh_dbpf::Tgi;
use oh_formats::{
    objd::{self, DirectedWallCutout},
    types,
};
use std::collections::HashMap;

/// Tiles along each side of the mask.
const SIDE: usize = 64;
/// Every quarter of a tile.
const WHOLE: u8 = 15;

/// What of an object keeps the snow away.
#[derive(Clone, Debug, PartialEq)]
pub(in super::super) enum Shelter {
    /// The footprint areas that have all these flags.
    Areas(u32),
    /// Both sides of a door.
    Openings(Vec<DirectedWallCutout>),
}

impl Shelter {
    pub(super) fn of(product: objd::Object) -> Option<Self> {
        /// Doors and gates.
        const PASSAGE: u32 = 0x28;
        /// Secondary flag of the other objects without snow around them.
        const CLEARED: u32 = 0x1000;
        const ENABLED: u32 = 4;
        let areas = if product.object_flags & PASSAGE != 0 {
            ENABLED | 1
        } else if product.secondary_flags & CLEARED != 0 {
            ENABLED | 2
        } else {
            return None;
        };
        let categories = CatalogPlacement {
            object_flags: product.object_flags,
            build_categories: product.build_categories,
            ..Default::default()
        }
        .categories();
        let door = product.object_flags & 0x10_0000 != 0 || categories & 0x4000_010a != 0;
        Some(if door {
            Self::Openings(product.wall_cutouts)
        } else {
            Self::Areas(areas)
        })
    }
}

/// Catalog answers, read once per product.
pub(in super::super) type Catalog = HashMap<Tgi, Option<Shelter>>;

/// Everything the mask reads of one object. Equal lists give equal masks.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Blocker {
    catalog: Tgi,
    placed: Placement,
    /// Live area flags; `None` before the areas are read.
    states: Option<[Vec<u32>; 2]>,
}

/// The objects of the ground floor that keep snow away.
pub(super) fn find(reader: &Reader, catalog: &mut Catalog, owners: &[u64]) -> Vec<Blocker> {
    let blocker = |&guid: &u64| {
        let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
        let key = object.catalog.filter(|key| key.type_id == types::OBJD)?;
        catalog
            .entry(key)
            .or_insert_with(|| {
                let bytes = crate::object_factory::saved_or_catalog(key).ok()??;
                Shelter::of(objd::catalog_entry(&bytes).ok()?)
            })
            .as_ref()?;
        let placed = Placement::read(reader, guid).filter(|placed| placed.level == 0)?;
        let states = match reader.footprints.get(&guid) {
            Some(ObjectFootprint::Loaded(state)) => Some(state.area_states()),
            _ => None,
        };
        Some(Blocker {
            catalog: key,
            placed,
            states,
        })
    };
    owners.iter().filter_map(blocker).collect()
}

/// The covered quarters of each tile, row by row, and the number of objects
/// whose areas cannot be read.
pub(super) fn covered(
    reader: &Reader,
    catalog: &Catalog,
    view: &LotView,
    blockers: &[Blocker],
) -> (Vec<u8>, usize) {
    let mut mask = Mask::default();
    let mut unread = 0;
    for Blocker {
        catalog: key,
        placed,
        ..
    } in blockers
    {
        match catalog.get(key) {
            Some(Some(Shelter::Openings(cutouts))) => mask.openings(*placed, cutouts),
            Some(Some(Shelter::Areas(flags))) => {
                if areas(reader, view, *placed, *flags, &mut mask).is_none() {
                    unread += 1;
                }
            }
            _ => {}
        }
    }
    (mask.0, unread)
}

/// Covers what the object's areas on its own floor touch: whole tiles, or
/// only the touched quarters when it stands diagonally.
fn areas(
    reader: &Reader,
    view: &LotView,
    placed: Placement,
    flags: u32,
    mask: &mut Mask,
) -> Option<()> {
    let read;
    let state: &FootprintState = match reader.footprints.get(&placed.owner) {
        None => return Some(()),
        Some(ObjectFootprint::Loaded(state)) => state,
        Some(ObjectFootprint::Saved(saved)) => {
            read = footprints::load(saved.clone()).ok()??;
            &read
        }
        Some(ObjectFootprint::Created(keys, _)) => {
            read = footprints::load_created(*keys).ok()??;
            &read
        }
        Some(ObjectFootprint::Unavailable) => return None,
    };
    let pose = reader.world.world_pose(placed.owner)?;
    let diagonal = placed.octant() & 1 != 0;
    for (points, ..) in state.placement_outlines(0, flags) {
        let outline: Vec<_> = points
            .iter()
            .map(|&[x, z]| {
                let local = view.local(pose.transform_point([x, 0., z]));
                [local.x, local.z]
            })
            .collect();
        for (tile, side) in sectors(view, 0, &outline)? {
            mask.cover(tile, if diagonal { 1 << side } else { WHOLE });
        }
    }
    Some(())
}

/// Covered quarters of every tile a lot can have.
struct Mask(Vec<u8>);

impl Default for Mask {
    fn default() -> Self {
        Self(vec![0; SIDE * SIDE])
    }
}

impl Mask {
    fn cover(&mut self, tile: [i32; 2], quarters: u8) {
        if let [Ok(x @ 0..=63), Ok(z @ 0..=63)] = tile.map(usize::try_from) {
            self.0[z * SIDE + x] |= quarters;
        }
    }

    /// A wall segment covers the square that stands on it, on the side that
    /// its direction gives. Doors list each segment in both directions.
    fn openings(&mut self, placed: Placement, cutouts: &[DirectedWallCutout]) {
        for (index, cut) in cutouts.iter().enumerate() {
            let [a, b] =
                rotate_door_segment([cut.start, cut.end], placed.octant(), (index / 2) as u32).map(
                    |p| [0, 1].map(|axis: usize| (p[axis] + placed.xz[axis]).round_ties_even()),
                );
            let along = [b[0] - a[0], b[1] - a[1]];
            let across = [-along[1], along[0]];
            let length = along[0] * along[0] + along[1] * along[1];
            if length == 0. {
                continue;
            }
            let corners = [a, b]
                .map(|p| [p, [p[0] + across[0], p[1] + across[1]]])
                .concat();
            let range = |axis: usize| {
                let ends = corners.iter().map(|p| p[axis]);
                let low = ends.clone().fold(f32::MAX, f32::min).max(0.) as i32;
                low..ends.fold(f32::MIN, f32::max).min(SIDE as f32) as i32
            };
            for z in range(1) {
                for x in range(0) {
                    for quarter in [1, 2, 4, 8] {
                        let centre = part_centre([x, z], quarter);
                        let from = [centre[0] - a[0], centre[1] - a[1]];
                        let inside = |edge: [f32; 2]| {
                            let share = from[0] * edge[0] + from[1] * edge[1];
                            share > 0. && share < length
                        };
                        if inside(along) && inside(across) {
                            self.cover([x, z], quarter);
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
