//! Doors, gates and flagged objects that keep snow off the ground.
//!
//! See `docs/scriptcore/WeatherControl.md`, section «Снег у предметов и дверей».

use super::super::super::{
    footprints::{on_carrier, ObjectFootprint},
    placement::areas::sectors,
    rooms::changes::Placement,
    Reader,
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

/// What the objects are asked for on every visit, each read once.
#[derive(Default)]
pub(in super::super) struct Shelters {
    products: HashMap<Tgi, Option<Shelter>>,
    footprints: Unloaded,
}

type Keys = [Option<Tgi>; 2];

/// Areas of footprints that the world itself has not read yet, with their
/// resource keys; `None` when they cannot be read.
#[derive(Default)]
struct Unloaded(HashMap<u64, (Keys, Option<FootprintState>)>);

impl Unloaded {
    fn read(
        &mut self,
        guid: u64,
        keys: Keys,
        load: impl FnOnce() -> anyhow::Result<Option<FootprintState>>,
    ) -> Option<&FootprintState> {
        if self.0.get(&guid).map_or(true, |(known, _)| *known != keys) {
            self.0.insert(guid, (keys, load().ok().flatten()));
        }
        self.0[&guid].1.as_ref()
    }
}

/// Everything the mask reads of one object. Equal lists give equal masks.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Blocker {
    /// Directed wall segments of a door, between tile corners of the lot.
    Door(Vec<[[f32; 2]; 2]>),
    /// World outlines of the areas on the ground.
    Areas {
        outlines: Vec<Vec<[f32; 2]>>,
        diagonal: bool,
    },
    /// An object whose areas cannot be read.
    Unread,
}

/// The objects of the ground floor that keep snow away.
pub(super) fn find(reader: &Reader, shelters: &mut Shelters, owners: &[u64]) -> Vec<Blocker> {
    let blocker = |&guid: &u64| blocker(reader, shelters, guid);
    owners.iter().filter_map(blocker).collect()
}

fn blocker(reader: &Reader, shelters: &mut Shelters, guid: u64) -> Option<Blocker> {
    let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
    let key = object.catalog.filter(|key| key.type_id == types::OBJD)?;
    let shelter = shelters
        .products
        .entry(key)
        .or_insert_with(|| {
            let bytes = crate::object_factory::saved_or_catalog(key).ok()??;
            Shelter::of(objd::catalog_entry(&bytes).ok()?)
        })
        .as_ref()?;
    let footprint = reader.footprints.get(&guid);
    let registered = match footprint {
        Some(ObjectFootprint::Saved(saved)) => saved.registered,
        Some(ObjectFootprint::Created(_, registered)) => *registered,
        Some(ObjectFootprint::Loaded(state)) => state.registered,
        Some(ObjectFootprint::Unavailable) => true,
        None => object.spatial.footprint,
    };
    // What a Sim carries moves with every frame, and so would the mask.
    if !registered || on_carrier(reader, guid) {
        return None;
    }
    let placed = Placement::read(reader, guid).filter(|placed| placed.level == 0)?;
    let flags = match shelter {
        Shelter::Openings(cutouts) => return Some(Blocker::Door(segments(placed, cutouts))),
        Shelter::Areas(flags) => *flags,
    };
    let unloaded = &mut shelters.footprints;
    let state = match footprint {
        Some(ObjectFootprint::Loaded(state)) => Some(state),
        Some(ObjectFootprint::Saved(saved)) => {
            unloaded.read(guid, saved.resources, || footprints::load(saved.clone()))
        }
        Some(ObjectFootprint::Created(keys, _)) => {
            unloaded.read(guid, *keys, || footprints::load_created(*keys))
        }
        Some(ObjectFootprint::Unavailable) | None => None,
    };
    let (Some(state), Some(pose)) = (state, reader.world.world_pose(guid)) else {
        return Some(Blocker::Unread);
    };
    let outline = |points: &[[f32; 2]]| {
        let world = points.iter().map(|&[x, z]| {
            let [x, _, z] = pose.transform_point([x, 0., z]);
            [x, z]
        });
        world.collect()
    };
    let areas = state.placement_outlines(0, flags);
    Some(Blocker::Areas {
        outlines: areas.map(|(points, ..)| outline(points)).collect(),
        diagonal: placed.octant() & 1 != 0,
    })
}

/// The wall segments of a door, turned with it and rounded to tile corners.
fn segments(placed: Placement, cutouts: &[DirectedWallCutout]) -> Vec<[[f32; 2]; 2]> {
    let turned = cutouts.iter().enumerate().map(|(index, cut)| {
        rotate_door_segment([cut.start, cut.end], placed.octant(), (index / 2) as u32)
            .map(|p| [0, 1].map(|axis: usize| (p[axis] + placed.xz[axis]).round_ties_even()))
    });
    turned.collect()
}

/// The covered quarters of each tile, row by row, and the number of objects
/// whose areas cannot be read.
pub(super) fn covered(view: &LotView, blockers: &[Blocker]) -> (Vec<u8>, usize) {
    let mut mask = Mask::default();
    let mut unread = 0;
    for blocker in blockers {
        let read = match blocker {
            Blocker::Door(segments) => {
                mask.openings(segments);
                Some(())
            }
            Blocker::Areas { outlines, diagonal } => mask.areas(view, outlines, *diagonal),
            Blocker::Unread => None,
        };
        unread += usize::from(read.is_none());
    }
    (mask.0, unread)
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

    /// Covers what the outlines touch: whole tiles, or only the touched
    /// quarters when the object stands diagonally.
    fn areas(&mut self, view: &LotView, outlines: &[Vec<[f32; 2]>], diagonal: bool) -> Option<()> {
        for outline in outlines {
            let local = |&[x, z]: &[f32; 2]| {
                let local = view.local([x, 0., z]);
                [local.x, local.z]
            };
            let outline: Vec<_> = outline.iter().map(local).collect();
            for (tile, side) in sectors(view, 0, &outline)? {
                self.cover(tile, if diagonal { 1 << side } else { WHOLE });
            }
        }
        Some(())
    }

    /// A wall segment covers the square that stands on it, on the side that
    /// its direction gives. Doors list each segment in both directions.
    fn openings(&mut self, segments: &[[[f32; 2]; 2]]) {
        for &[a, b] in segments {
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
