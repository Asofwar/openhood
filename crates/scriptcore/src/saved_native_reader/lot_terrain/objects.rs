//! The objects that stand on the ground of a lot while it is edited.
//!
//! An object that needs level ground, and a Sim, refuse an edit of the tiles
//! they stand on. A plant and an object that can stand on a slope follow the
//! ground and keep their point, level and facing.

use std::collections::{BTreeSet, HashMap};

use anyhow::{Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{
    lot::{fence_posts, parse_key_table},
    objd::{self, build},
    types,
};
use oh_world::native_objects::NativeObjectState;

use super::super::{
    footprints::{self, pair, ObjectFootprint},
    lot_queries::with_world,
    motion,
    offscreen_road::slope,
    sight, wall_placement, Reader,
};
use super::bytes;
use crate::{
    footprints::{reach, read_resources},
    route_plan::Unsupported,
    route_search::{
        planner::world_grid::{bounds, overlap},
        world::SavedSearchWorld,
        world_lot::LotView,
    },
    special_lot_placement::CatalogPlacement,
};

type Point = [f32; 2];

/// What the object does when the ground under it changes.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Rest {
    Stays,
    /// It stands right on the ground.
    Ground,
    /// It keeps the depth at which it was planted.
    Planted,
    /// It floats on the water over the ground, or lies on the ground without
    /// any.
    Afloat,
    /// It stands on the fence post nearest to it.
    OnPost,
    /// It stands where the ground meets the wall behind it, or hangs at a
    /// height of its own over that.
    AtWall {
        hung: bool,
    },
    /// It is held by the floor above, this far under it.
    UnderCeiling(f32),
    /// It moves, but the height over the ground is not established. The word
    /// names what decides it.
    Unknown(&'static str),
}

struct Standing {
    guid: u64,
    position: [f32; 3],
    /// With their bounds. `None` when the areas cannot be read. Then only the
    /// point counts.
    outlines: Option<Vec<(Vec<Point>, [f32; 4])>>,
    point: Point,
    /// Refuses an edit of its tiles.
    blocks: bool,
    rest: Rest,
}

type Keys = [Option<Tgi>; 2];

/// What every edit of a session asks again, and the notes it has written.
#[derive(Default)]
pub(in crate::saved_native_reader) struct Known {
    /// `None` for resources that cannot be read.
    reaches: HashMap<Keys, Option<Reach>>,
    /// Whether the product is a building shell.
    shells: HashMap<Tgi, bool>,
    written: BTreeSet<&'static str>,
}

#[derive(Clone, Copy)]
struct Reach {
    /// The number of placement areas, `None` without their resource.
    areas: Option<usize>,
    distance: f32,
}

impl Known {
    fn reach(&mut self, keys: Keys) -> Option<Reach> {
        *self.reaches.entry(keys).or_insert_with(|| {
            let [placement, slots] = read_resources(keys).ok()?;
            let areas = placement.as_ref().map(|resource| resource.areas.len());
            let placement = placement.iter().flat_map(|resource| &resource.areas);
            let slots = slots.iter().flat_map(|resource| &resource.slots);
            let outlines = placement.chain(slots).map(|area| area.points.as_slice());
            Some(Reach {
                areas,
                distance: reach(outlines),
            })
        })
    }

    /// Whether the areas of the object certainly end before a point so far from
    /// it. That needs no outline.
    fn misses(&mut self, reader: &Reader, object: &NativeObjectState, distance: f32) -> bool {
        /// The pivot of a diagonal object lies up to 0.55 m from its place.
        const PIVOT: f32 = 0.55;
        let guid = object.guid;
        if object.spatial.sim
            || reader.lanes.contains_key(&guid)
            || reader.world.dynamic_footprint(guid, false).is_some()
        {
            return false;
        }
        let own = match reader.footprints.get(&guid) {
            None => return !object.spatial.footprint,
            Some(ObjectFootprint::Unavailable) => None,
            Some(ObjectFootprint::Loaded(state)) => Some(state.reach()),
            Some(ObjectFootprint::Created(keys, _)) => self.reach(*keys).map(|r| r.distance),
            // Another number of areas means that the game made them itself.
            Some(ObjectFootprint::Saved(saved)) => self
                .reach(saved.resources)
                .filter(|r| r.areas.map_or(true, |n| n == saved.states[0].len()))
                .map(|r| r.distance),
        };
        own.is_some_and(|own| distance > footprints::reach(reader, guid, own) + PIVOT)
    }
}

/// What stands on the ground level of a lot near the edited vertices.
pub(super) struct Objects {
    lot: u64,
    near: Vec<Standing>,
}

/// An object that follows the ground.
pub(super) struct Follower {
    guid: u64,
    lift: Lift,
}

/// Its height over the ground.
enum Lift {
    Over(f32),
    /// That of the lot's water, which changes with the ground.
    Water(u64),
    /// This much over the ground at the wall.
    Wall(u64, f32),
    /// This far under the floor above.
    Ceiling(u64, f32),
}

/// The tiles that share any of the vertices from `low` to `high`.
fn tiles(low: [u32; 2], high: [u32; 2]) -> [f32; 4] {
    let [x, z] = low.map(|v| v as f32 - 1.);
    let [end_x, end_z] = high.map(|v| v as f32 + 1.);
    [x, z, end_x, end_z]
}

impl Standing {
    fn reaches(&self, area: [f32; 4]) -> bool {
        let [x, z, end_x, end_z] = area;
        let Some(outlines) = &self.outlines else {
            return (x..=end_x).contains(&self.point[0]) && (z..=end_z).contains(&self.point[1]);
        };
        let square = [[x, z], [end_x, z], [end_x, end_z], [x, end_z]];
        outlines
            .iter()
            .any(|(outline, bounds)| overlap(&square, area, outline, *bounds))
    }
}

impl Objects {
    /// Everything that reaches into the tiles around the vertices. A lot
    /// without routing data is edited without its objects.
    pub(super) fn read(
        reader: &mut Reader,
        package: &Package,
        id: u64,
        [low, high]: [[u32; 2]; 2],
    ) -> Self {
        let area = tiles(low, high);
        let candidates = candidates(reader, id, area);
        for &guid in &candidates {
            footprints::load_saved(reader, guid);
            footprints::load_created(reader, guid);
        }
        let near = with_world(reader, Some(package), |world| {
            let lot = world.lot(id).ok_or(Unsupported)?;
            let objects = candidates.iter().filter_map(|&guid| {
                let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
                let standing = outlines(reader, world, lot, object)?;
                let reaches = standing.reaches(area);
                reaches.then(|| standing.decide(reader, world, object))
            });
            Ok(objects.collect())
        });
        let near = near.unwrap_or_else(|Unsupported| {
            note(reader, id, "routing");
            Vec::new()
        });
        Self { lot: id, near }
    }

    /// Whether an object refuses an edit of the four tiles around the vertex.
    pub(super) fn refuse(&self, vertex: [u32; 2]) -> bool {
        let area = tiles(vertex, vertex);
        let mut blocking = self.near.iter().filter(|object| object.blocks);
        blocking.any(|object| object.reaches(area))
    }

    /// Those that follow the ground at the vertices, which still has its old
    /// height. A vertex tells whether that changes, or only the water.
    pub(super) fn followers(
        &self,
        reader: &mut Reader,
        package: &Package,
        vertices: impl Iterator<Item = ([u32; 2], bool)> + Clone,
    ) -> Vec<Follower> {
        let mut followers = Vec::new();
        let mut shell = None;
        for object in &self.near {
            let afloat = object.rest == Rest::Afloat;
            let mut vertices = vertices.clone().filter(|&(_, raised)| raised || afloat);
            if object.rest == Rest::Stays || !vertices.any(|(v, _)| object.reaches(tiles(v, v))) {
                continue;
            }
            let guid = object.guid;
            let lift = match object.rest {
                Rest::Unknown(reason) => Err(reason),
                Rest::Planted => ground(reader, package, object.position)
                    .map(|ground| Lift::Over(object.position[1] - ground))
                    .ok_or("ground"),
                Rest::Afloat => Ok(Lift::Water(self.lot)),
                Rest::AtWall { hung } => wall_ground(reader, package, self.lot, guid)
                    .map(|ground| {
                        if hung {
                            object.position[1] - ground
                        } else {
                            0.
                        }
                    })
                    .map(|over| Lift::Wall(self.lot, over))
                    .ok_or("wall"),
                Rest::UnderCeiling(below) => {
                    if *shell.get_or_insert_with(|| has_shell(reader, self.lot)) {
                        Err("shell")
                    } else {
                        Ok(Lift::Ceiling(self.lot, below))
                    }
                }
                Rest::OnPost => post_top(package, self.lot, object.point)
                    .map(Lift::Over)
                    .ok_or("fence"),
                Rest::Ground | Rest::Stays => Ok(Lift::Over(0.)),
            };
            match lift {
                Ok(lift) => followers.push(Follower { guid, lift }),
                Err(reason) => note(reader, guid, reason),
            }
        }
        followers
    }
}

/// Puts the followers on the ground as it is now.
pub(super) fn settle(reader: &mut Reader, followers: &[Follower]) -> Result<()> {
    if followers.is_empty() {
        return Ok(());
    }
    let package = crate::save_resource_scope::active_package()?.context("missing lot package")?;
    for follower in followers {
        let guid = follower.guid;
        if let Err(reason) = place(reader, &package, follower) {
            note(reader, guid, reason);
        }
    }
    Ok(())
}

fn place(
    reader: &mut Reader,
    package: &Package,
    &Follower { guid, ref lift }: &Follower,
) -> Result<(), &'static str> {
    let (pose, holder) = reader.world.edit_frame(guid).ok_or("pose")?;
    if holder.is_some() {
        return Err("held");
    }
    let floor = |reader: &Reader| ground(reader, package, pose.position).ok_or("ground");
    let (base, height) = match *lift {
        Lift::Over(height) => (floor(reader)?, height),
        Lift::Water(lot) => {
            let height = water_lift(reader, package, lot, pose.position).ok_or("water")?;
            (floor(reader)?, height)
        }
        Lift::Ceiling(lot, below) => {
            let ceiling = ceiling(reader, package, lot, pose.position).ok_or("ceiling")?;
            let base = floor(reader)?;
            (base, ceiling - below - base)
        }
        Lift::Wall(lot, height) => {
            let base = wall_ground(reader, package, lot, guid).ok_or("wall")?;
            (base, height)
        }
    };
    motion::set_height(reader, guid, base + height).ok_or("place")?;
    // The Location keeps the height over the ground.
    let stored = reader.components.get(&guid).map_or(0., |c| c.elevation);
    if stored != height {
        reader.components.entry(guid).or_default().elevation = height;
    }
    Ok(())
}

/// An edit of the ground is answered even when one object near it is not. Each
/// reason is written once a session, and no call counts as unsupported.
fn note(reader: &mut Reader, guid: u64, reason: &'static str) {
    if reader.terrain_objects.written.insert(reason) {
        eprintln!("TERRAIN_NOTE object={guid:016X} stays reason={reason}");
    }
}

fn ground(reader: &Reader, package: &Package, [x, _, z]: [f32; 3]) -> Option<f32> {
    with_world(reader, Some(package), |world| {
        world.floor_height_at(x, z, 0, false)
    })
    .ok()
}

/// The floor over the ground level.
fn ceiling(reader: &Reader, package: &Package, lot: u64, at: [f32; 3]) -> Option<f32> {
    with_world(reader, Some(package), |world| {
        let lot = world.lot(lot).ok_or(Unsupported)?;
        let floor = lot.floor(lot.local(at), 1)?;
        Ok((floor + f64::from(lot.origin[1])) as f32)
    })
    .ok()
}

/// Whether a building shell stands on the lot. Its rooms have ceilings of their
/// own, which are not established.
fn has_shell(reader: &mut Reader, lot: u64) -> bool {
    const SHELL: u32 = 1 << 26;
    let mut shells = std::mem::take(&mut reader.terrain_objects.shells);
    let found = reader.world.iter().any(|object| {
        let key = object.catalog.filter(|key| key.type_id == types::OBJD);
        let placed = object.location;
        let placed = placed.and_then(|at| reader.location_fields(object, at));
        let (Some(key), Some(placed)) = (key, placed) else {
            return false;
        };
        placed.lot == lot
            && *shells.entry(key).or_insert_with(|| {
                let data = crate::object_factory::saved_or_catalog(key);
                let product = data.map(|data| data.map(|data| objd::routing(&data)));
                match product {
                    Ok(None) => false,
                    Ok(Some(Ok(product))) => product.object_flags & SHELL != 0,
                    _ => true,
                }
            })
    });
    reader.terrain_objects.shells = shells;
    found
}

/// The ground half a metre behind the object, where the wall stands. An object
/// turned to a corner of the grid takes the ground under itself.
fn wall_ground(reader: &Reader, package: &Package, lot: u64, guid: u64) -> Option<f32> {
    const BEHIND: f32 = 0.5;
    /// The cosine of half an eighth of a turn.
    const ALONG_GRID: f32 = 0.923_879_5;
    let pose = reader.world.transform_pose(guid)?;
    let behind = pose.transform_point([0., 0., -BEHIND]);
    let points = [pose.position, behind];
    let local = with_world(reader, Some(package), |world| {
        let lot = world.lot(lot).ok_or(Unsupported)?;
        Ok(points.map(|point| lot.local(point)))
    });
    let [at, wall] = local.ok()?;
    let along = (wall.x - at.x).abs().max((wall.z - at.z).abs());
    let point = if along > BEHIND * ALONG_GRID {
        behind
    } else {
        pose.position
    };
    ground(reader, package, point)
}

/// How far the fence post at the grid point nearest to the lot point rises over
/// the ground, zero without a post.
fn post_top(package: &Package, lot: u64, point: Point) -> Option<f32> {
    /// Taken for a model without a height.
    const DEFAULT_TOP: f32 = 3.;
    const LOW_WALL: f32 = 1.;
    let key = |type_id| Tgi {
        type_id,
        group: 0,
        instance: lot,
    };
    let Some(posts) = bytes(package, key(fence_posts::TYPE)).ok()? else {
        return Some(0.);
    };
    let corner = point.map(|v| (v + 0.5).floor());
    let posts = fence_posts::parse(&posts).ok()?;
    let mut posts = posts.iter();
    let Some(post) = posts.find(|post| (post.floor, post.position) == (0, corner)) else {
        return Some(0.);
    };
    let keys = bytes(package, key(types::LOT_KEYS)).ok()??;
    let product = *parse_key_table(&keys).ok()?.keys.get(&post.preset)?;
    let data = crate::object_factory::saved_or_catalog(product).ok()??;
    let (models, _) = build::fence_models(&data).ok()?;
    let [_, high] = sight::bridge::model_bounds(models.post.or(models.straight)?)?;
    let top = if high[1] < 0.001 {
        DEFAULT_TOP
    } else {
        high[1]
    };
    Some(if models.on_wall { top + LOW_WALL } else { top })
}

/// How far the water of the lot stands over its ground level at the point: in
/// a pool, a built fountain, a pond of the lot or the sea.
fn water_lift(reader: &Reader, package: &Package, lot: u64, at: [f32; 3]) -> Option<f32> {
    const POOL: u32 = 3;
    const POOL_DEPTH: f32 = 2.75;
    const FOUNTAIN_DEPTH: f32 = 0.75;
    let sea = reader
        .routing
        .as_ref()
        .and_then(|routing| routing.sea_level);
    with_world(reader, Some(package), |world| {
        let lot = world.lot(lot).ok_or(Unsupported)?;
        let point = lot.local(at);
        let tile = [point.x.floor() as i32, point.z.floor() as i32];
        if lot.in_pool(point, 0)? && lot.foundation_kind(tile, 0)? == Some(POOL) {
            return Ok(POOL_DEPTH);
        }
        if lot.raised_water(point, 0)? {
            return Ok(FOUNTAIN_DEPTH);
        }
        let ground = lot.floor(point, 0)?;
        let sea = sea.map(|level| f64::from(level - lot.origin[1]));
        let mut levels = lot.water_at(point)?.into_iter().chain(sea);
        let over = levels.find(|level| *level > ground);
        Ok(over.map_or(0., |level| (level - ground) as f32))
    })
    .ok()
}

/// The objects on the ground level of the lot that may reach into the area. What
/// a holder carries goes with the holder, but a Sim has a body of its own.
fn candidates(reader: &mut Reader, lot: u64, [x, z, end_x, end_z]: [f32; 4]) -> Vec<u64> {
    let mut known = std::mem::take(&mut reader.terrain_objects);
    let objects = reader.world.iter().filter(|object| {
        let held = object.transform.is_some_and(|t| t.parent.is_some());
        let Some(at) = object.location.filter(|_| object.spatial.sim || !held) else {
            return false;
        };
        let placed = reader.location_fields(object, at);
        let beyond = [x - at.x, at.x - end_x, z - at.z, at.z - end_z];
        placed.is_some_and(|placed| (placed.lot, placed.level) == (lot, 0))
            && !known.misses(reader, object, beyond.into_iter().fold(0., f32::max))
    });
    let found = objects.map(|object| object.guid).collect();
    reader.terrain_objects = known;
    found
}

/// The object with its areas on the ground level of this lot.
fn outlines(
    reader: &Reader,
    world: &SavedSearchWorld<'_>,
    lot: &LotView,
    object: &NativeObjectState,
) -> Option<Standing> {
    let guid = object.guid;
    let sim = object.spatial.sim;
    let pose = reader.world.transform_pose(guid)?;
    let outlines = if sim {
        // Its Location tells the level. The height does not once the ground has
        // moved by a storey.
        Ok(vec![pair::body_outline(reader, guid, lot)])
    } else {
        let areas = world.pair_outlines(guid, 0);
        areas.map(|areas| areas.into_iter().map(|(points, _)| points).collect())
    };
    let outlines = outlines.map(|outlines| {
        let outlines = outlines.into_iter();
        let bounded = outlines.filter_map(|outline| bounds(&outline).map(|b| (outline, b)));
        bounded.collect()
    });
    let point = lot.local(pose.position);
    Some(Standing {
        guid,
        position: pose.position,
        outlines: outlines.ok(),
        point: [point.x, point.z],
        blocks: false,
        rest: Rest::Stays,
    })
}

impl Standing {
    fn decide(
        mut self,
        reader: &Reader,
        world: &SavedSearchWorld<'_>,
        object: &NativeObjectState,
    ) -> Self {
        const ON_CEILING: u32 = 0x400;
        let uneven = slope::stands_on_slope(reader, world, object);
        let solid = object.spatial.model && object.spatial.footprint;
        // One that cannot be read lets the ground be edited.
        self.blocks = object.spatial.sim
            || solid
                && matches!(uneven, Ok(false))
                && world.catalog(self.guid).is_ok_and(|catalog| {
                    !catalog.is_some_and(|c| c.object_flags & ON_CEILING != 0)
                });
        self.rest = match uneven {
            Ok(uneven) => rest(reader, object, uneven),
            Err(Unsupported) => Rest::Unknown("areas"),
        };
        self
    }
}

/// How the object follows the ground. `uneven` tells whether it can stand on
/// a slope.
fn rest(reader: &Reader, object: &NativeObjectState, uneven: bool) -> Rest {
    /// Selected by the catalog alone.
    const GROUND_SUBCATEGORY: u64 = 0x8000_0000;
    const GROUND_CATEGORIES: u32 = 0xE00;
    /// Some products of this category stay. Which ones is not established.
    const POSTS: u32 = 0x80;
    const ON_WATER: u32 = 0x8_0000;
    const WITH_WATER: u32 = 0x1_0000;
    const AT_CEILING: u32 = 0x800_0000;
    const STOREY_UNDER_CEILING: u32 = 0x400;
    const CEILING_THICKNESS: f32 = 0.15;
    const STOREY: f32 = 2.85;
    const AT_WALL: u32 = 0x403F;
    const ON_FENCE: u32 = 0x10;

    let held = object.transform.map_or(true, |t| t.parent.is_some());
    let registered = pair::state(reader, object.guid);
    if held || matches!(&registered, Ok(None)) {
        return Rest::Stays;
    }
    let Ok(Some(areas)) = registered else {
        return Rest::Unknown("areas");
    };
    if !areas.registered || reader.routes.followers.contains_key(&object.guid) {
        return Rest::Stays;
    }
    if object.spatial.sim {
        return Rest::Ground;
    }
    if object.spatial.tree {
        return Rest::Planted;
    }
    let key = object.catalog.filter(|key| key.type_id == types::OBJD);
    let data = match key.map(crate::object_factory::saved_or_catalog) {
        // Without an entry in the catalog only the ground counts, no post.
        None | Some(Ok(None)) => return if uneven { Rest::Ground } else { Rest::Stays },
        Some(Ok(Some(data))) => data,
        Some(Err(_)) => return Rest::Unknown("catalog"),
    };
    let Ok(product) = objd::catalog_entry(&data) else {
        return Rest::Unknown("catalog");
    };
    let categories = CatalogPlacement {
        object_flags: product.object_flags,
        build_categories: product.build_categories,
        ..Default::default()
    }
    .categories();
    // The water of a pond goes down with every edited vertex, and these are put
    // on it whatever else holds for them.
    if product.object_flags & ON_WATER != 0 || product.secondary_flags & WITH_WATER != 0 {
        return Rest::Afloat;
    }
    let on_wall = wall_placement::hangs(&product, object.location);
    let by_catalog = product.first_subcategories & GROUND_SUBCATEGORY != 0
        || categories & GROUND_CATEGORIES != 0;
    if !by_catalog && (!uneven || on_wall) {
        return Rest::Stays;
    }
    if categories & POSTS != 0 {
        Rest::Unknown("post")
    } else if !product.wall_cutouts.is_empty() {
        Rest::Unknown("wall_cutout")
    } else if product.wall_placement & AT_WALL != 0 {
        Rest::AtWall { hung: on_wall }
    } else if areas.any_placement_surface(ON_FENCE) {
        Rest::OnPost
    } else if product.object_flags & AT_CEILING != 0 {
        Rest::UnderCeiling(CEILING_THICKNESS)
    } else if product.object_flags & STOREY_UNDER_CEILING != 0 {
        Rest::UnderCeiling(CEILING_THICKNESS + STOREY)
    } else {
        Rest::Ground
    }
}
