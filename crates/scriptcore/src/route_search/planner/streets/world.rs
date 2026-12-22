//! Saved-world adapter for outdoor planning and line-of-sight tests.

use std::collections::BTreeSet;

use crate::{
    road_network::BridgeDeck, route_plan::Unsupported, route_search::world::SavedSearchWorld,
};

use super::{
    super::{
        job::{PlanParams, PlanPoint},
        path::{self, LotExit, LotExits, PathPlan, PathWorld, Waypoint},
    },
    add,
    closest::{Access, Ranking, Water, LOOK_OTHER, LOOK_OWN},
    lanes::Profile,
    off_world,
    preferences::Tuning,
    ray::Segment,
    scale,
    waypoints::{Query, StreetGraph},
    Point,
};

fn plan_point([x, z]: Point, level: i32) -> PlanPoint {
    PlanPoint { x, z, level }
}

pub(crate) fn analyze_streets(
    world: &SavedSearchWorld<'_>,
    data: &mut PathPlan,
    flags: u32,
    mode: u32,
    params: &PlanParams,
) -> Result<(), Unsupported> {
    if data.nodes.len() < 2 {
        return Ok(());
    }
    let Some(roads) = &world.routing.ok_or(Unsupported)?.roads else {
        return Ok(());
    };
    Profile {
        roads,
        flags,
        mode,
        car_distance: crate::travel_settings::distances().car.unwrap_or(30.),
        mark_crossings: super::mark_crossings()?,
    }
    .align(
        data,
        |a, b| path::clear_ray(world, plan_point(a, 0), plan_point(b, 0), params),
        |[x, z]: Point| {
            world.world_point_routable(0x7C, x, z, std::f32::consts::FRAC_1_SQRT_2, f32::MAX)
        },
    )
}

fn bridge_for(
    world: &SavedSearchWorld<'_>,
    point: Point,
) -> Result<Option<BridgeDeck>, Unsupported> {
    let Some(roads) = &world.routing.ok_or(Unsupported)?.roads else {
        return Ok(None);
    };
    roads.bridge_for_point(
        point,
        |id| world.bridge_slots(id),
        |id| world.bridge_footprint(id, point),
    )
}

fn crosses_pond(world: &SavedSearchWorld<'_>, ray: Segment) -> Result<bool, Unsupported> {
    let routing = world.routing.ok_or(Unsupported)?;
    for pond in &routing.ponds {
        let Some(segment) = ray.clip(pond.tiles) else {
            continue;
        };
        let submerged = |point| {
            Ok(pond.water_at(point)
                && world.ground_sample(point, 0, true, false, false)? < pond.water_level
                && bridge_for(world, point)?.is_none())
        };
        if submerged(segment.0)?
            || submerged(segment.1)?
            || segment.terrain_crosses(
                pond.water_level,
                |block, origin, delta| world.terrain_hit(block, origin, delta),
                submerged,
            )?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn crosses_sea(world: &SavedSearchWorld<'_>, ray: Segment) -> Result<bool, Unsupported> {
    let sea = world.sea_level.unwrap_or(-100.);
    let submerged = |p| Ok(world.ground_sample(p, 0, true, true, false)? <= sea);
    Ok(submerged(ray.0)?
        || submerged(ray.1)?
        || ray.terrain_crosses(
            sea,
            |block, origin, delta| world.terrain_hit(block, origin, delta),
            submerged,
        )?)
}

/// Test the whole segment. Traversing a single water region takes a
/// separate path before pond, sea and midpoint queries on land.
pub(crate) fn world_ray(
    world: &SavedSearchWorld<'_>,
    mut mask: u32,
    from: Point,
    to: Point,
    step: f32,
    radius: f32,
    params: &PlanParams,
) -> Result<bool, Unsupported> {
    if step < 0.1 || !step.is_finite() || !from.into_iter().chain(to).all(f32::is_finite) {
        return Ok(false);
    }
    let routing = world.routing.ok_or(Unsupported)?;
    let extents = routing.extents.ok_or(Unsupported)?;
    let extension = off_world(extents, from) || off_world(extents, to);
    let ray = Segment(from, to);
    let blocked = || world.segment_blocked(from, to, params, false);
    if !extension {
        if let Some(bridge) = bridge_for(world, from)? {
            if bridge.holds(to, |id| world.bridge_footprint(id, to))? {
                return Ok(true);
            }
        }
        let grid = &routing.grid;
        let region = grid.region(grid.cell(from));
        if !matches!(region, 0 | 127) && region == grid.region(grid.cell(to)) {
            if mask & 0x40 != 0 && blocked()? {
                return Ok(false);
            }
            return ray.water_walk(|p| {
                world.water_cell_open(region, grid.cell(p), params.path_type & 0xCF00)
            });
        }
    }
    let mut visit = |bits, [x, z]: Point| world.world_point_routable(bits, x, z, radius, f32::MAX);
    if mask & 0x10 != 0 {
        if !ray.sample(0x10, 1., &mut visit)? {
            return Ok(false);
        }
        mask &= !0x10;
    }
    if !extension {
        if mask & 0x20 != 0 && crosses_pond(world, ray)? {
            return Ok(false);
        }
        if mask & 0x40 != 0 {
            if blocked()? {
                return Ok(false);
            }
            for tile in ray.tiles(routing.graph.dimensions) {
                if world
                    .world_contours(tile)?
                    .iter()
                    .any(|poly| ray.crosses(poly))
                {
                    return Ok(false);
                }
            }
        }
        if mask & 4 != 0 && crosses_sea(world, ray)? {
            return Ok(false);
        }
        mask &= !0x64;
    }
    ray.sample(mask, step, &mut visit)
}

fn streets<'a>(world: &'a SavedSearchWorld<'_>) -> Result<StreetGraph<'a>, Unsupported> {
    let routing = world.routing.ok_or(Unsupported)?;
    let changes = world
        .updated_exits
        .get_or_init(|| {
            super::waypoints::exit_changes(
                world.portals.iter().map(|(_, lot)| &*lot.connectivity),
                &routing.components,
            )
        })
        .as_ref()
        .map_err(|_| Unsupported)?;
    Ok(StreetGraph {
        graph: &routing.graph,
        components: &routing.components,
        extents: routing.extents.ok_or(Unsupported)?,
        changes,
    })
}

pub(crate) fn waypoint_blocked(
    world: &SavedSearchWorld<'_>,
    key: Waypoint,
) -> Result<bool, Unsupported> {
    let streets = streets(world)?;
    Ok(streets.blocked(streets.components.dense(key)?))
}

pub(crate) fn lot_waypoint(
    world: &SavedSearchWorld<'_>,
    lot: u64,
) -> Result<Option<Waypoint>, Unsupported> {
    let Some(view) = world.lot(lot) else {
        return Ok(None);
    };
    let [a, _, c, _] = view.corners();
    streets(world)?.lot_centre(scale(add(a, c), 0.5))
}

pub(super) fn exit_position(
    world: &SavedSearchWorld<'_>,
    [x, z]: Point,
    [tile, local]: Waypoint,
) -> Result<Option<Point>, Unsupported> {
    let Some(view) = world.lot_containing(x, z)? else {
        return Ok(None);
    };
    let Some(portals) = world.lot_portals(view.id, None) else {
        return Ok(None);
    };
    let lot = portals.prepared(portals.lot.lot_area)?;
    let packed = u32::from(tile) << 16 | u32::from(local);
    let Some(&slot) = lot.connectivity.edge_waypoints.get(&packed) else {
        return Ok(None);
    };
    // The candidate scan and the path's boundary lookup compare bytes.
    if slot >= lot.connectivity.edge_count as u8 {
        return Ok(None);
    }
    Ok(lot
        .portal(lot.lot_area, u16::from(slot))
        .map(|p| p.waypoint_position))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn waypoints(
    world: &SavedSearchWorld<'_>,
    from: Point,
    to: Point,
    lot: Option<u64>,
    ignore_lot: bool,
    mut flags: u32,
    params: &PlanParams,
    skip_ray: bool,
    limit: usize,
) -> Result<Vec<Waypoint>, Unsupported> {
    const RADIUS: f32 = std::f32::consts::FRAC_1_SQRT_2;
    let mask = if flags & 0x1000 != 0 { 0x58 } else { 0x7C };
    let open = || world.world_point_routable(mask, from[0], from[1], RADIUS, f32::MAX);
    if flags & 0x100 == 0 && !open()? {
        return Ok(Vec::new());
    }
    if let Some(id) = lot.filter(|_| !ignore_lot) {
        return if flags & 7 == 0 {
            Ok(Vec::new())
        } else {
            Ok(lot_waypoint(world, id)?.into_iter().collect())
        };
    }
    let routing = world.routing.ok_or(Unsupported)?;
    if flags & 0x3000 == 0x3000 {
        let region = routing.grid.region(routing.grid.cell(from));
        if !matches!(region, 0 | 127) {
            return Ok(vec![[u16::MAX, u16::from(region)]]);
        }
    }
    if flags & 7 == 0 {
        return Ok(Vec::new());
    }
    if flags & 0x2000 == 0 && bridge_for(world, from)?.is_some() {
        flags = (flags & !5) | 0x802;
    }
    let query = Query {
        from,
        to,
        flags,
        ignore_lot,
    };
    let mut skip = skip_ray || flags & 7 == 2;
    let mut checked = flags & 0x100 == 0;
    streets(world)?.find(
        query,
        limit,
        |centre, key| exit_position(world, centre, key),
        |p| {
            let Some(roads) = &routing.roads else {
                return Ok(false);
            };
            roads.on_bridge_axis(
                p,
                |id| world.bridge_slots(id),
                |id| world.bridge_footprint(id, p),
            )
        },
        |p| {
            if !skip && !checked {
                checked = true;
                skip = !open()?;
            }
            let bits = if ignore_lot { mask } else { mask | 1 };
            Ok(skip || world_ray(world, bits, from, p, 1., RADIUS, params)?)
        },
    )
}

pub(crate) fn nearest_component(
    world: &SavedSearchWorld<'_>,
    from: Point,
    to: Point,
) -> Result<Option<u8>, Unsupported> {
    let keys = waypoints(
        world,
        from,
        to,
        None,
        false,
        0x107,
        &PlanParams::default(),
        true,
        1,
    )?;
    let Some(&first) = keys.first() else {
        return Ok(None);
    };
    world
        .routing
        .ok_or(Unsupported)?
        .components
        .get(first)
        .map(Some)
}

pub(crate) fn same_component(
    world: &SavedSearchWorld<'_>,
    points: [PlanPoint; 2],
) -> Result<bool, Unsupported> {
    let [a, b] = points.map(|p| [p.x, p.z]);
    let Some(first) = nearest_component(world, a, b)? else {
        return Ok(false);
    };
    Ok(nearest_component(world, b, a)? == Some(first))
}

pub(crate) fn lot_exits(
    world: &SavedSearchWorld<'_>,
    lot: Option<u64>,
    from: PlanPoint,
    to: PlanPoint,
    reachable: &BTreeSet<u32>,
    params: &PlanParams,
    options: u32,
) -> Result<LotExits, Unsupported> {
    let Some(routing) = world.routing else {
        return Ok(LotExits::default());
    };
    super::exits::gather(
        world,
        &routing.graph,
        lot,
        [from, to],
        reachable,
        params,
        options,
    )
}

fn endpoint_water(
    world: &SavedSearchWorld<'_>,
    endpoint: PlanPoint,
    lot: Option<u64>,
    sea: f32,
) -> Result<Water, Unsupported> {
    let grid = &world.routing.ok_or(Unsupported)?.grid;
    let point = [endpoint.x, endpoint.z];
    let region = grid.region(grid.cell(point));
    if !matches!(region, 0 | 127)
        && (lot.and_then(|id| world.lot(id)).is_some_and(|v| v.special)
            || world.floor_height_at(endpoint.x, endpoint.z, endpoint.level, false)? <= sea)
    {
        return Ok(Water {
            region,
            component: u8::MAX,
        });
    }
    Ok(Water {
        region: 0,
        component: nearest_component(world, point, point)?.unwrap_or(u8::MAX),
    })
}

fn access(
    world: &SavedSearchWorld<'_>,
    exit: &LotExit,
    level: i32,
    special: bool,
    deep: bool,
    sea: f32,
) -> Result<Access, Unsupported> {
    let routing = world.routing.ok_or(Unsupported)?;
    let index = routing.components.dense(exit.waypoint)?;
    let node = routing.graph.nodes.get(index).ok_or(Unsupported)?;
    let shore = node.usage & 0x1f == 21;
    let [tile, slot] = exit.waypoint;
    let key = (u32::from(tile) << 16) | u32::from(slot);
    let [x, z] = exit.point;
    let wet = shore
        && !matches!(routing.grid.shore_region(key, deep), 0 | 127)
        && (special || world.floor_height_at(x, z, level, false)? < sea);
    Ok(Access {
        shore,
        wet,
        component: routing.components.get(exit.waypoint)?,
    })
}

/// The path planner supplies endpoints in start/goal order for both calls.
/// Ranking always puts the side being changed first.
pub(crate) fn closest_wps(
    world: &SavedSearchWorld<'_>,
    sides: &mut [LotExits; 2],
    points: [PlanPoint; 2],
    params: &PlanParams,
    options: [u32; 2],
    flags: u32,
    side: usize,
) -> Result<Option<Waypoint>, Unsupported> {
    let [start, goal] = sides;
    let (here, there) = match side {
        0 => (start, goal),
        1 => (goal, start),
        _ => return Err(Unsupported),
    };
    let Some(id) = here.lot.filter(|_| !here.exits.is_empty()) else {
        return Ok(None);
    };
    let Some(portals) = world.lot_portals(id, Some(params.path_type)) else {
        return Ok(None);
    };
    let lot = world.lot(id).ok_or(Unsupported)?;
    let level = portals.lot.connectivity.ground_level();
    here.level = level;
    here.area = portals.lot.lot_area;
    let [from, to] = [points[side], points[1 - side]];
    let ranking = Ranking {
        points: [[from.x, from.z], [to.x, to.z]],
        options: [options[side], options[1 - side]],
        tuning: Tuning::load()?,
    };
    ranking.boundaries(
        here,
        there,
        |id| Ok(world.lot(id).ok_or(Unsupported)?.corners()),
        |a, b, floor| path::clear_ray(world, plan_point(a, 0), plan_point(b, floor), params),
    )?;
    let force = ranking.entrance(
        here,
        [lot.width as f32, lot.depth as f32],
        world.filter.options[0] & 0x4000_0000 != 0,
        || portals.point_area(from),
    )?;
    let deep = flags & 0x8000 != 0;
    let sea = world.sea_level.unwrap_or(-100.) - if deep { 0.75 } else { 0. };
    let water = if here.flags & LOOK_OTHER != 0 {
        Some(endpoint_water(world, to, there.lot, sea)?)
    } else if here.flags & LOOK_OWN != 0 {
        Some(endpoint_water(world, from, here.lot, sea)?)
    } else {
        None
    };
    let rotation = if here.flags & 0x400 != 0 && params.follower != 0 {
        world.transform(params.follower)?.map(|pose| pose.0)
    } else {
        None
    };
    ranking
        .score(here, there, force, rotation, water, |exit| {
            access(world, exit, level, lot.special, deep, sea)
        })
        .map(Some)
}
