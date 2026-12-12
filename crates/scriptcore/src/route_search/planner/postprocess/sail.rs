//! Sea crossings and the start of a boat segment.
//! See docs/scriptcore/RoutePostprocessSail.md.

use super::super::job::PlanPoint;
use super::water::{self, point, xz, WaterWorld, SHALLOW, WADE};
use super::{PlanNode, PlanParams, PostprocessWorld, Unsupported};
use crate::route_search::candidate::is_water_path;

mod saved;

const BOAT: u16 = 0x800;
const MARGIN: u16 = WADE | SHALLOW;
const CLASS: u16 = BOAT | MARGIN;
const KEEP: u16 = 0x2000;
const BOAT_PATH: u32 = 0xe00;
const ENTRY_DISTANCE: f32 = 3.25;

pub(crate) trait SailWorld: WaterWorld {
    /// World lot id and its diving-lot flag.
    fn sail_lot(&self, at: PlanPoint) -> Result<Option<(u64, bool)>, Unsupported>;
    fn sail_room(&self, lot: u64, at: PlanPoint) -> Result<u16, Unsupported>;
    fn sail_host(&self) -> Result<bool, Unsupported>;
    fn sail_open(
        &self,
        at: PlanPoint,
        lot: Option<u64>,
        params: &PlanParams,
    ) -> Result<bool, Unsupported>;
}

/// The two passes share the plan but probe different surfaces. Keep the
/// original nodes until every requested world query has answered.
pub(super) fn process(
    world: &impl PostprocessWorld,
    nodes: &mut Vec<PlanNode>,
    flags: u32,
    params: &PlanParams,
) -> Result<bool, Unsupported> {
    let marked = shoreline(world, nodes, flags, params, world.sea_level())?;
    *nodes = move_entry(world, &marked)?;
    Ok(true)
}

fn classify(
    world: &impl SailWorld,
    at: PlanPoint,
    sea: f32,
    bridges: bool,
    check: bool,
    params: &PlanParams,
) -> Result<u16, Unsupported> {
    if !(0..=1).contains(&at.level) {
        return Ok(0);
    }
    let floor = world.water_floor(at, true, bridges)?;
    if at.level == 0 && world.pond_level(at, bridges)?.is_some() {
        return Ok(0);
    }
    let lot = world.sail_lot(at)?;
    if let Some((id, diving)) = lot {
        if world.sail_room(id, at)? != 0 || (diving && at.level == 0) {
            return Ok(0);
        }
    }
    if !world.sail_host()? {
        return Ok(0);
    }
    let relative = floor - sea;
    if relative < -0.75 {
        if !check {
            return Ok(BOAT);
        }
        let mut travel = *params;
        if !is_water_path(travel.path_type & 0xcf00) {
            travel.path_type = BOAT_PATH;
        }
        if world.sail_open(at, lot.map(|(id, _)| id), &travel)? {
            return Ok(BOAT);
        }
    }
    Ok(if matches!(lot, Some((_, true))) && at.level == 1 {
        BOAT
    } else if relative < -0.5 {
        WADE
    } else if relative < 0. {
        SHALLOW
    } else {
        0
    })
}

fn mark(mut node: PlanNode, flags: u32) -> PlanNode {
    if node.flags & BOAT != 0 {
        node.kind = 13;
        node.tag = 0xa582;
        if flags & 0x800 != 0 {
            node.flags |= 0x40;
        }
    }
    node
}

fn shoreline(
    world: &impl SailWorld,
    nodes: &[PlanNode],
    flags: u32,
    params: &PlanParams,
    sea: f32,
) -> Result<Vec<PlanNode>, Unsupported> {
    let mut out = Vec::with_capacity(nodes.len());
    let mut pending = Vec::new();
    let mut previous = if flags & 0x1000_0000 != 0 { BOAT } else { 0 };
    let mut stable = previous;
    for (index, &original) in nodes.iter().enumerate() {
        let mut node = original;
        let probe = node.flags & KEEP == 0;
        if probe {
            node.flags |= classify(
                world,
                point(xz(node), node.level),
                sea,
                previous == 0,
                previous != BOAT,
                params,
            )?;
        }
        let current = node.flags & CLASS;
        if index > 0 && probe && previous != current {
            let returning = current == stable;
            let mut from = nodes[index - 1];
            if current & MARGIN == 0 {
                // Returning to the same side keeps the excursion. Crossing
                // directly from land to sea or back discards it.
                if returning {
                    out.append(&mut pending);
                } else {
                    pending.clear();
                }
            } else if let Some(last) = pending.last() {
                from = *last;
            }
            let entering = current == BOAT;
            let [left, right] = water::boundary(xz(from), xz(node), |p| {
                let class = classify(world, point(p, from.level), sea, false, entering, params)?;
                Ok(class == previous || (entering && class & MARGIN != 0))
            })?;
            let mut edge = if entering {
                let (y, _) = world.water_surface(point(right, 0), true, false)?;
                water::place(from, right, y)
            } else {
                let y = world.water_floor(point(left, 0), false, true)?;
                water::place(from, left, y)
            };
            edge.flags |= if entering { BOAT } else { previous };
            if edge.flags & MARGIN == 0 {
                pending.clear();
                out.push(mark(edge, flags));
            } else if !pending.is_empty() {
                pending.push(edge);
            } else if returning {
                out.push(edge);
            }
        }
        previous = current;
        if current & MARGIN != 0 {
            pending.push(node);
        } else {
            stable = current;
            pending.clear();
            out.push(mark(node, flags));
        }
    }
    out.append(&mut pending);
    Ok(out)
}

/// The accumulated distance uses extended precision for the differences.
/// For the search interval the individual deltas first round to f32.
fn entry_point(
    world: &impl SailWorld,
    from: PlanNode,
    to: PlanNode,
    distance: f32,
) -> Result<PlanNode, Unsupported> {
    let a = xz(from);
    let b = xz(to);
    let dx = f64::from(b[0] - a[0]);
    let dz = f64::from(b[1] - a[1]);
    let mut lo = (f64::from(distance) - (dx * dx + dz * dz).sqrt()) as f32;
    let mut hi = distance;
    let [left, _] = water::boundary(a, b, |_| {
        let mid = (lo + hi) * 0.5;
        let before = mid < ENTRY_DISTANCE;
        if before {
            lo = mid;
        } else {
            hi = mid;
        }
        Ok(before)
    })?;
    let (y, _) = world.water_surface(point(left, 0), true, false)?;
    Ok(water::place(from, left, y))
}

fn move_entry(world: &impl SailWorld, nodes: &[PlanNode]) -> Result<Vec<PlanNode>, Unsupported> {
    let mut out = Vec::with_capacity(nodes.len());
    let Some(&first) = nodes.first() else {
        return Ok(out);
    };
    out.push(first);
    let lot = |node| {
        world
            .sail_lot(point(xz(node), 0))
            .map(|v| v.map_or(0, |(id, _)| id))
    };
    let mut entry = None;
    for (index, pair) in nodes.windows(2).enumerate() {
        let (from, to) = (pair[0], pair[1]);
        let boat = to.flags & BOAT != 0;
        if let Some((origin, mut distance)) = entry.take() {
            if boat {
                let dx = f64::from(to.position[0]) - f64::from(from.position[0]);
                let dz = f64::from(to.position[2]) - f64::from(from.position[2]);
                distance = (f64::from(distance) + (dx * dx + dz * dz).sqrt()) as f32;
            }
            let same = lot(to)? == origin;
            if boat && same && distance >= ENTRY_DISTANCE {
                out.push(entry_point(world, from, to, distance)?);
            } else if boat && same && index + 2 < nodes.len() {
                entry = Some((origin, distance));
                continue;
            } else {
                out.push(from);
            }
        } else if boat && from.flags & BOAT == 0 {
            entry = Some((lot(to)?, 0.0));
            continue;
        }
        out.push(to);
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
