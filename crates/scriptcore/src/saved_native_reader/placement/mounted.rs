//! Placement probes over the mounted world's routing and physics indexes.

use super::super::{
    ground_height, index_node, manager_of_object, offscreen_road::slope,
    rooms::terrain_surface::Filter, rounding_margin, route_candidates::PlacementBodies, sight,
    with_query_cache, NativeObjectState, RangeCache, RangeRecord, Reader, READERS,
};
use super::{
    count_rejected, depth, lot_mounted, slope_facing, trace_rejected, Candidate, Pose, Search,
    SearchLog, Step, Unsupported, ROUTABLE, SIDEWALKS, STREETS,
};
use crate::route_search::{
    candidate::CandidateWorld,
    planner::job::JobRandom,
    world::{RouteFilter, SavedSearchWorld},
    world_candidate::WorldSources,
    SearchWorld,
};
use std::{
    cell::{Cell, OnceCell},
    collections::{HashMap, HashSet},
    sync::{LazyLock, Mutex},
};

const CLEARANCE: f32 = 1.3;
/// The placement step is one representable float below FRAC_PI_4.
pub(super) fn angle_step() -> f32 {
    f32::from_bits(0x3f49_0fda)
}

pub(super) struct LotOptions {
    pub(super) facings: u32,
    pub(super) room: i32,
    pub(super) platform: i32,
    pub(super) ignored: Vec<u64>,
    pub(super) depth: [f32; 2],
    pub(super) scale: i32,
}

#[cfg(test)]
impl Default for LotOptions {
    fn default() -> Self {
        Self {
            facings: 255,
            room: -1,
            platform: -1,
            ignored: Vec::new(),
            depth: [0.; 2],
            scale: 1,
        }
    }
}

pub(super) struct Request {
    pub(super) object: u64,
    pub(super) start: [f32; 3],
    pub(super) direction: i32,
    pub(super) initial: i32,
    pub(super) flags: u32,
    pub(super) world_only: bool,
    pub(super) radius: f32,
    pub(super) lot: LotOptions,
}

fn new_random() -> Mutex<JobRandom> {
    let seed = if crate::random::deterministic() {
        1337
    } else {
        crate::random::clock_seed()
    };
    Mutex::new(JobRandom(seed))
}

static WORLD: LazyLock<Mutex<JobRandom>> = LazyLock::new(new_random);
static LOT: LazyLock<Mutex<JobRandom>> = LazyLock::new(new_random);

/// Starts the draws of the lot search again, so that one search does not
/// change the answer of the next.
#[cfg(test)]
pub(super) fn draw_again() {
    let mut random = LOT.lock().unwrap();
    *random = JobRandom(1337);
}

/// World and lot probes keep independent sequences between requests.
pub(super) fn draw_facing(on_lot: bool) -> u32 {
    let mut random = if on_lot { &LOT } else { &WORLD }
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    random.below(8)
}

/// The script query cache covers saved script owners. The physics query
/// also sees native-only and recently joined bodies, and a standalone effect
/// contributes a five-metre box whose centre the script query leaves open.
fn additional_bodies(reader: &Reader, range: &RangeCache) -> HashMap<u64, RangeRecord> {
    let mut extra = HashMap::new();
    for object in reader.world.iter() {
        let spatial = object.spatial;
        if !spatial.query_visible || spatial.physics_visible_for_los.is_none() {
            continue;
        }
        let id = object.guid;
        let effect = spatial.effect && !spatial.model && !spatial.sim;
        if !effect && range.spatial.contains_key(&id) {
            continue;
        }
        let Some(group) = manager_of_object(reader, id) else {
            continue;
        };
        if group != reader.global_object_group && !reader.lot_ids.contains(&group) {
            continue;
        }
        let record = if effect {
            effect_record(reader, id)
        } else {
            RangeRecord::new(reader, id)
        };
        extra.insert(id, record);
    }
    extra
}

fn effect_record(reader: &Reader, id: u64) -> RangeRecord {
    let Ok(Some(centre)) = reader.route_body_center(id) else {
        return RangeRecord::Unshaped(sight::UnshapedReach::Unknown);
    };
    let Some(node) = index_node(centre, (3_f32 * 2.5 * 2.5).sqrt()) else {
        return RangeRecord::Never;
    };
    let exact = reader.world.saved_world_transform(id).is_some();
    RangeRecord::Measured {
        centre,
        drop: 0.,
        margin: if exact { 0. } else { rounding_margin(centre) },
        node: Some(node),
    }
}

type ExtraBodies = OnceCell<HashMap<u64, RangeRecord>>;

/// The small-body probe asks for any visible shape, including the subject.
/// A definite hit makes the order of uncertain records immaterial.
fn occupied(reader: &Reader, extra: &ExtraBodies, center: [f32; 3]) -> Result<bool, Unsupported> {
    with_query_cache(reader, |cache| {
        let range = cache.range(reader);
        let extra = extra.get_or_init(|| additional_bodies(reader, range));
        let mut uncertain = None;
        let mut hit = |id: u64, near: Option<bool>| {
            if near.is_none() {
                uncertain.get_or_insert(id);
            }
            near == Some(true)
        };
        let mut indexed = |i| {
            let (id, near, visible, _) = range.evaluate(i, center, CLEARANCE);
            visible && !extra.contains_key(&id) && hit(id, near)
        };
        let known = match range.grid.candidates(center, CLEARANCE) {
            Some(ids) => ids.into_iter().any(|i| indexed(i as usize)),
            None => (0..range.records.len()).any(indexed),
        };
        if known
            || extra
                .iter()
                .any(|(&id, record)| hit(id, record.answer(center, CLEARANCE).0))
        {
            Ok(true)
        } else if let Some(id) = uncertain {
            super::refuse("world_occupancy", || {
                format!("center={center:?} uncertain={id:016X}")
            })
        } else {
            Ok(false)
        }
    })
}

/// Lazy for probes that miss the map, and discarded before calling the validator.
#[derive(Default)]
struct ProbeCache {
    extra: ExtraBodies,
    bodies: OnceCell<PlacementBodies>,
    bounds: OnceCell<Result<Option<slope::Bounds>, Unsupported>>,
    limit: OnceCell<Result<Option<f32>, Unsupported>>,
}

pub(in crate::saved_native_reader) fn model_bounds(
    reader: &Reader,
    subject: &NativeObjectState,
) -> Result<Option<slope::Bounds>, Unsupported> {
    if subject.spatial.model {
        let bounds = sight::bridge::object_bounds(reader, subject)?;
        Ok(Some(bounds.unwrap_or(sight::INITIAL_MODEL_BOUNDS)))
    } else if subject.spatial.tree {
        Err(Unsupported)
    } else {
        Ok(None)
    }
}

pub(super) fn rotation(facing: u32) -> [f32; 4] {
    let angle = facing as f32 * angle_step();
    let (s, c) = f64::from(angle * 0.5).sin_cos();
    [0., s as f32, 0., c as f32]
}

struct WorldPose {
    pose: Pose,
    ocean: Option<f32>,
}

#[allow(clippy::too_many_arguments)]
fn candidate(
    reader: &Reader,
    cache: &ProbeCache,
    subject: &NativeObjectState,
    world: &SavedSearchWorld<'_>,
    request: &Request,
    initial: u32,
    [x, y, z]: [f32; 3],
    about: &dyn Fn() -> String,
) -> Result<Option<WorldPose>, Unsupported> {
    let mut flags = request.flags;
    let custom = flags & depth::CUSTOM != 0;
    if flags & (depth::POND | 0x1800) != 0 {
        flags &= !(STREETS | SIDEWALKS);
    }
    let routable = world.world_point_routable(
        if custom { 0x58 } else { 0x7c },
        x,
        z,
        std::f32::consts::FRAC_1_SQRT_2,
        f32::MAX,
    );
    let mut point = Candidate {
        position: [x, y, z],
        routable: Step::WorldRoutable.named(routable, about)?,
    };
    let lifted = point.apply_pond_height(
        flags,
        || Ok(world.catalog(subject.guid)?.map_or(0, |c| c.object_flags)),
        || world.water_level_at(x, z, true),
    );
    Step::WorldPondHeight.named(lifted, about)?;
    let routing = Step::WorldRouting.named(reader.routing.as_ref().ok_or(Unsupported), about)?;
    let roads = routing.roads.as_ref();
    let bounds = || {
        let bounds = *cache.bounds.get_or_init(|| model_bounds(reader, subject));
        Step::WorldBounds.named(bounds, about)
    };
    let chosen = Cell::new((initial, point.position));
    let mut ocean = None;
    // The rule tested last. It is the one that rejects a closed point.
    let rule = Cell::new("world_unroutable");
    let open = point.available(
        flags,
        || {
            if flags & depth::POND != 0 {
                rule.set("world_off_pond");
                let pond = depth::on_pond(world, request.start, [x, z], bounds()?, initial);
                if !Step::WorldOnPond.named(pond, about)? {
                    return Ok(false);
                }
            }
            if flags & depth::OCEAN != 0 {
                let angle = depth::ocean_angle(reader, world, point.position, bounds()?, false);
                ocean = Step::WorldOcean.named(angle, about)?;
            }
            let mut facing = initial;
            let limit = *cache
                .limit
                .get_or_init(|| slope::limit(reader, world, subject));
            if let Some(limit) = Step::WorldSlopeLimit.named(limit, about)? {
                let bounds = bounds()?;
                let slot = slope_facing(initial, |slot| {
                    slope::flat(point.position, rotation(slot), bounds, limit, |xz| {
                        world.ground_sample(xz, 0, true, false, false)
                    })
                });
                rule.set("world_slope");
                let Some(slot) = Step::WorldSlope.named(slot, about)? else {
                    return Ok(false);
                };
                facing = slot;
            }
            let mut position = point.position;
            if custom {
                let sample =
                    depth::Depth::probe(world, [x, z], false, bounds()?, request.lot.depth);
                rule.set("world_depth");
                let Some(sample) = Step::WorldDepth.named(sample, about)? else {
                    return Ok(false);
                };
                let slot = depth::orientation(facing, request.lot.facings, |slot| {
                    sample.fits(world, slot)
                });
                rule.set("world_depth_fit");
                let Some(slot) = Step::WorldDepthFit.named(slot, about)? else {
                    return Ok(false);
                };
                facing = slot;
                position[1] = sample.water;
            }
            chosen.set((facing, position));
            Ok(true)
        },
        || Step::WorldBridge.named(world.bridge_at(x, z), about),
        || {
            rule.set("world_road");
            roads.is_some_and(|data| data.on_road([x, z]))
        },
        || {
            rule.set("world_sidewalk");
            roads.is_some_and(|data| data.on_sidewalk([x, z], true))
        },
        |_| {
            rule.set("world_occupied");
            let (facing, at) = chosen.get();
            if let Some([low, high]) = bounds()? {
                if custom || (high[0] - low[0]).max(high[2] - low[2]) > CLEARANCE {
                    let wide = cache
                        .bodies
                        .get_or_init(|| {
                            PlacementBodies::new(reader, subject.guid, &request.lot.ignored)
                        })
                        .occupied(at, [low, high], rotation(facing));
                    return Step::WorldWideOccupancy.named(wide, about);
                }
            }
            // The uncertain body is named by the probe itself.
            Step::WorldOccupancy.covering(|| occupied(reader, &cache.extra, at), about)
        },
    )?;
    if !open {
        trace_rejected(rule.get(), || format!("{} point=[{x}, {z}]", about()));
    }
    let (facing, position) = chosen.get();
    Ok(open.then_some(WorldPose {
        pose: (position, facing as f32 * angle_step()),
        ocean,
    }))
}

struct WorldProbe {
    pose: Option<WorldPose>,
    crossing: Option<(u64, [f32; 3])>,
}

fn material(
    handle: u32,
    package: &oh_dbpf::Package,
    flags: u32,
    position: [f32; 3],
) -> Result<bool, Unsupported> {
    let Some(filter) = Filter::from_options(flags) else {
        return Ok(true);
    };
    let mut readers = READERS.lock().map_err(|_| Unsupported)?;
    let reader = readers
        .active
        .as_mut()
        .filter(|r| r.handle == handle)
        .ok_or(Unsupported)?;
    filter
        .allows(reader, package, position, false)
        .map_err(|_| Unsupported)
}

/// Reacquire the current subject and lot after any rejected managed probe.
fn crossed_lot(
    request: &Request,
    package: &oh_dbpf::Package,
    handle: u32,
    id: u64,
    anchor: [f32; 3],
) -> Result<Option<lot_mounted::Placement>, Unsupported> {
    let readers = READERS.lock().map_err(|_| Unsupported)?;
    let reader = readers
        .active
        .as_ref()
        .filter(|r| r.handle == handle)
        .ok_or(Unsupported)?;
    let Some(subject) = reader
        .world
        .handle_for_guid(request.object)
        .and_then(|key| reader.world.get(key))
    else {
        count_rejected("object_missing");
        return Ok(None);
    };
    let ground = |x, z| ground_height(reader, package, x, z);
    let world = SavedSearchWorld::for_lot_queries(reader, package, &reader.routes.cache, &ground)
        .ok_or(Unsupported)?;
    let lot = world.lot(id).ok_or(Unsupported)?;
    lot_mounted::Placement::new(request, package, reader, subject, &world, lot, anchor)
}

/// Answers a script. A search without a place says why in the log.
pub(super) fn find(
    request: Request,
    package: Option<&oh_dbpf::Package>,
    validate: impl FnMut([f32; 3], f32) -> Result<bool, Unsupported>,
) -> Result<Option<([f32; 3], f32)>, Unsupported> {
    let log = SearchLog::default();
    let result = search(&request, package, &log, validate);
    log.end(&request, &result);
    result
}

/// Dispatch the initial probe before drawing a world-space angle.
pub(super) fn search(
    request: &Request,
    package: Option<&oh_dbpf::Package>,
    log: &SearchLog,
    mut validate: impl FnMut([f32; 3], f32) -> Result<bool, Unsupported>,
) -> Result<Option<([f32; 3], f32)>, Unsupported> {
    let (object, flags, start) = (request.object, request.flags, request.start);
    let about = || {
        format!(
            "object={object:016X} flags={flags:#x} start={start:?} lot=none level=none candidates={}",
            log.tried.get()
        )
    };
    let (handle, lot, extents) = {
        let readers =
            Step::WorldReaderLock.named(READERS.lock().map_err(|_| Unsupported), about)?;
        let reader =
            Step::WorldNoReader.named(readers.active.as_ref().ok_or(Unsupported), about)?;
        let Some(subject) = reader
            .world
            .handle_for_guid(request.object)
            .and_then(|h| reader.world.get(h))
        else {
            log.count("object_missing");
            return Ok(None);
        };
        let package = Step::WorldPackage.named(package.ok_or(Unsupported), about)?;
        let [x, _, z] = request.start;
        if request.flags & ROUTABLE != 0 && (!x.is_finite() || !z.is_finite()) {
            // The facing draw precedes the search. No finite offset can reach a
            // routable cell or a bridge from this horizontal position.
            draw_facing(false);
            log.count("world_start_not_finite");
            return Ok(None);
        }
        let mut search = None;
        if !request.world_only {
            let ground = |x, z| ground_height(reader, package, x, z);
            let world =
                SavedSearchWorld::for_lot_queries(reader, package, &reader.routes.cache, &ground)
                    .ok_or(Unsupported);
            let world = Step::WorldLotQueries.named(world, about)?;
            if let Some(lot) = Step::WorldStartLot.named(world.lot_containing(x, z), about)? {
                log.lot.set(Some(lot.id));
                search = log.during(|| {
                    let at = request.start;
                    lot_mounted::Placement::new(request, package, reader, subject, &world, lot, at)
                })?;
                if search.is_none() {
                    return Ok(None);
                }
            }
        }
        (
            reader.handle,
            search,
            reader.routing.as_ref().and_then(|w| w.extents),
        )
    };
    let package = Step::WorldPackage.named(package.ok_or(Unsupported), about)?;
    if let Some(search) = lot {
        return search.find(request, package, handle, log, validate);
    }
    let [x0, z0, x1, z1] = Step::WorldExtents.named(extents.ok_or(Unsupported), about)?;
    let side = (x1 - x0).max(z1 - z0) as u32;
    let probes = Search::new(
        request.start,
        request.direction,
        request.initial,
        request.radius,
        side,
    );
    let mut probes = Step::WorldSearch.named(probes, about)?;
    let initial = draw_facing(false);
    let mut tried = HashSet::new();
    probes.find_placement(
        |points| {
            let _counting = log.counting();
            // Release READERS before invoking a script that may call us again.
            let readers =
                Step::WorldReaderLock.named(READERS.lock().map_err(|_| Unsupported), about)?;
            let reader =
                Step::WorldNoReader.named(readers.active.as_ref().ok_or(Unsupported), about)?;
            let reader = Step::WorldReaderChanged.named(
                Some(reader)
                    .filter(|r| r.handle == handle)
                    .ok_or(Unsupported),
                about,
            )?;
            let ground = |x, z| ground_height(reader, package, x, z);
            let world = SavedSearchWorld::from_routing(
                reader,
                package,
                &reader.routes.cache,
                &ground,
                WorldSources::default(),
                RouteFilter::default(),
                None,
            )
            .ok_or(Unsupported);
            let world = Step::WorldMap.named(world, about)?;
            Step::WorldFailure.named(world.world_failure(), about)?;
            // A validator can change the set of objects between probes.
            let Some(subject) = reader
                .world
                .handle_for_guid(request.object)
                .and_then(|key| reader.world.get(key))
            else {
                count_rejected("object_missing");
                return Ok(None);
            };
            let cache = ProbeCache::default();
            for [x, z] in points {
                log.tried.set(log.tried.get() + 1);
                let y = world.ground_sample([x, z], 0, true, true, false);
                let y = Step::WorldGround.named(y, about)?;
                let anchor = [x, y, z];
                let pose = candidate(
                    reader, &cache, subject, &world, request, initial, anchor, &about,
                )?;
                // A crossing invokes plain lot placement with zero depth limits.
                let crossing = if request.world_only || request.flags & depth::CUSTOM != 0 {
                    None
                } else {
                    Step::WorldCrossing
                        .named(world.lot_containing(x, z), about)?
                        // A stationary houseboat can be the initial lot but
                        // does not divert a search already walking the world.
                        .filter(|lot| !lot.houseboat && tried.insert(lot.id))
                        .map(|lot| (lot.id, anchor))
                };
                if pose.is_some() || crossing.is_some() {
                    return Ok(Some(WorldProbe { pose, crossing }));
                }
            }
            Ok(None)
        },
        |probe| {
            if let Some(WorldPose {
                pose: (position, angle),
                ocean,
            }) = probe.pose
            {
                if !Step::WorldMaterial
                    .named(material(handle, package, request.flags, position), about)?
                {
                    log.count("material");
                } else if Step::WorldValidator.named(validate(position, angle), about)? {
                    return Ok(Some((position, ocean.unwrap_or(angle))));
                } else {
                    log.count("script");
                }
            }
            // Exhaust a lot at most once, then resume at the next world offset.
            // Its tile anchor uses the sampled ground, even for floating objects.
            if let Some((id, anchor)) = probe.crossing {
                let crossed = Request {
                    lot: LotOptions {
                        ignored: Vec::new(),
                        depth: [0.; 2],
                        ..request.lot
                    },
                    ..*request
                };
                let inner = SearchLog::default();
                inner.lot.set(Some(id));
                // The lot search names its own refusals.
                let lot = Step::WorldCrossedLot.covering(
                    || inner.during(|| crossed_lot(&crossed, package, handle, id, anchor)),
                    || format!("{} crossed={id:016X}", about()),
                )?;
                let found = lot.map_or(Ok(None), |search| {
                    search.find(&crossed, package, handle, &inner, &mut validate)
                });
                inner.trace(&crossed, &found);
                log.absorb(inner.tried.get(), &inner.rejected.borrow());
                return found;
            }
            Ok(None)
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_narrow_model_fits_along_the_contour_in_both_directions() {
        let bounds = [[-0.5, 0., -0.05], [0.5, 1., 0.05]];
        let facing = slope_facing(0, |slot| {
            slope::flat([2., 1., 4.], rotation(slot), Some(bounds), 0.1, |[x, _]| {
                Ok(x)
            })
        });
        assert_eq!(facing, Ok(Some(6)));
    }
}
