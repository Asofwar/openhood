//! Choosing the component and running a lot-local cell search.
//! See docs/scriptcore/RoutePortals.md.

use super::{
    connectivity::{LotConnectivity, PortalGoal},
    find_link::ComponentSearch,
    path::PlanNode,
    point_check::open_class,
    portal_cost::PortalObject,
    portal_search::NodePoint,
    portal_state::{PortalCheckCache, LOCKED},
    quadtree::{Cell, CellStart},
    tunnels::{footprint, footprint_id, TUNNEL},
};
use crate::route_plan::Unsupported;

/// Bit toggled for the second attempt on a newly closed start cell.
pub(crate) const RELAXED: u32 = 1 << 19;

/// Lot-local queries shared by component selection and portal path planning.
pub(crate) trait ComponentWorld {
    /// Copy the active route filters when a new plan cache is created.
    fn configure(&self, cache: &mut PortalCheckCache);
    fn area(&self, point: NodePoint) -> Result<u16, Unsupported>;
    fn cell_class(
        &self,
        cache: &PortalCheckCache,
        point: NodePoint,
    ) -> Result<Option<i8>, Unsupported>;
    fn has_tree(&self, level: i32) -> bool;
    /// Diagnostics: [`super::portal_cost::PortalCostWorld::trace_closed`]
    /// of the portal searches over this lot.
    fn trace_closed(
        &self,
        _portal: &PortalObject,
        _cause: &'static str,
        _point: Option<NodePoint>,
    ) {
    }
    fn query_state(
        &self,
        cache: &mut PortalCheckCache,
        portal: &PortalObject,
        second: bool,
    ) -> Result<u32, Unsupported>;
    fn saved_class(&self, id: u64, level: i32) -> Result<Option<i8>, Unsupported>;
    fn search_cells(
        &self,
        cache: &PortalCheckCache,
        starts: &[CellStart],
        focus: NodePoint,
        weight: f32,
        records: &[PortalGoal],
        cells: Option<&mut Vec<Cell>>,
    ) -> Result<Option<(usize, Vec<PlanNode>)>, Unsupported>;
}

/// Local positions and constraints for one component query.
#[derive(Clone, Copy)]
pub(crate) struct Query<'a> {
    pub(crate) start: NodePoint,
    pub(crate) focus: NodePoint,
    pub(crate) weight: f32,
    pub(crate) goals: &'a [PortalGoal],
    pub(crate) any_area: bool,
    pub(crate) strict: bool,
}

/// A successful search preserves the original goal ordinal.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Outcome {
    pub(crate) status: u32,
    pub(crate) index: usize,
    pub(crate) nodes: Vec<PlanNode>,
    pub(crate) cells: Vec<Cell>,
}

impl Outcome {
    fn failed(status: u32) -> Self {
        Self {
            status,
            ..Self::default()
        }
    }
}

/// Only change the affected footprint classes, leaving the source lot immutable.
fn prepare<W: ComponentWorld>(
    world: &W,
    lot: &LotConnectivity,
    area: u16,
    cache: &mut PortalCheckCache,
) -> Result<(), Unsupported> {
    let Some(record) = lot.areas.get(usize::from(area)) else {
        return Ok(());
    };
    for portal in &record.internal {
        let level = portal.ends[0].level;
        if !(-4..=12).contains(&level) || !world.has_tree(level) {
            continue;
        }
        let id = footprint_id(portal.number, TUNNEL);
        let index = cache.footprints.iter().position(|p| p.id == id);
        let old = match index {
            Some(i) => cache.footprints[i].class,
            None if cache.removed_footprints.contains(&id) => continue,
            None => match world.saved_class(id, level)? {
                Some(class) => class,
                None => continue,
            },
        };
        let class = if world.query_state(cache, portal, false)? == LOCKED {
            8
        } else {
            0
        };
        if old != class {
            if let Some(index) = index {
                cache.footprints[index].class = class;
            } else {
                let mut shape = footprint(lot.lot_id, portal, TUNNEL);
                shape.class = class;
                cache.footprints.push(shape);
            }
        }
    }
    Ok(())
}

fn open<W: ComponentWorld>(
    world: &W,
    cache: &PortalCheckCache,
    p: NodePoint,
) -> Result<bool, Unsupported> {
    Ok(world.cell_class(cache, p)?.is_some_and(open_class))
}

fn probe_start<W: ComponentWorld>(
    world: &W,
    cache: &PortalCheckCache,
    request: Query<'_>,
    area: u16,
    current: NodePoint,
    destination: Destination,
) -> Result<Option<NodePoint>, Unsupported> {
    if open(world, cache, current)? {
        return Ok(Some(current));
    }
    if request.strict {
        return Ok(None);
    }
    let wide = destination == Destination::Goal
        && cache
            .params
            .is_some_and(|p| matches!(p.path_type & 0xcf00, 0x4100 | 0x4200 | 0x4300));
    let mut fallback = None;
    for ring in 1..=8 {
        let radius = f64::from(if wide { 1 << ring } else { ring }) * 0.5;
        for direction in 0..8 {
            let angle = f64::from(direction) * f64::from(std::f32::consts::FRAC_PI_4);
            let (sin, cos) = angle.sin_cos();
            let p = NodePoint {
                x: (f64::from(request.start.x) + radius * sin) as f32,
                z: (f64::from(request.start.z) + radius * cos) as f32,
                level: request.start.level,
            };
            if open(world, cache, p)? {
                if world.area(p)? == area {
                    return Ok(Some(p));
                }
                if destination == Destination::Goal {
                    fallback.get_or_insert(p);
                }
            }
        }
    }
    Ok(fallback)
}

fn attempt<W: ComponentWorld>(
    world: &W,
    cache: &PortalCheckCache,
    request: Query<'_>,
    area: u16,
    probe: NodePoint,
    destination: Destination,
) -> Result<Outcome, Unsupported> {
    if !world.has_tree(probe.level) {
        return Ok(Outcome::failed(2));
    }
    let start = CellStart {
        point: request.start,
        probe,
    };
    let mut best = None;
    let mut weight = f32::MIN;
    for record in request.goals {
        let p = record.point;
        if world.has_tree(p.level)
            && open(world, cache, p)?
            && record.size > weight
            && (destination == Destination::Door || world.area(p)? == area || request.any_area)
        {
            best = Some(p);
            weight = record.size;
        }
    }
    let Some(mut focus) = best else {
        return Ok(Outcome::failed(4));
    };
    let focus_open = destination == Destination::Goal && open(world, cache, request.focus)?;
    if focus_open && request.weight.partial_cmp(&weight) != Some(std::cmp::Ordering::Greater) {
        focus = request.focus;
        weight = request.weight;
    }
    let mut cells = Vec::new();
    let trace = (cache.flags & 15 == 15).then_some(&mut cells);
    match world.search_cells(cache, &[start], focus, weight, request.goals, trace)? {
        Some((index, nodes)) if index < request.goals.len() => Ok(Outcome {
            status: 0,
            index,
            nodes,
            cells,
        }),
        Some(_) => Err(Unsupported),
        None => Ok(Outcome::failed(5)),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Destination {
    Goal,
    Door,
}

/// Walk to a specific portal without considering other goal positions.
pub(crate) fn leg<W: ComponentWorld>(
    world: &W,
    lot: &LotConnectivity,
    cache: &mut PortalCheckCache,
    start: NodePoint,
    end: NodePoint,
) -> Result<Outcome, Unsupported> {
    let goal = PortalGoal {
        point: end,
        size: 1.0,
        ..PortalGoal::default()
    };
    route(
        world,
        lot,
        cache,
        Query {
            start,
            focus: end,
            weight: 1.0,
            goals: &[goal],
            any_area: true,
            strict: false,
        },
        Destination::Door,
    )
}

/// Route from the query point, falling back to a nearby start cell.
pub(crate) fn search<W: ComponentWorld>(
    world: &W,
    lot: &LotConnectivity,
    cache: &mut PortalCheckCache,
    request: Query<'_>,
) -> Result<Outcome, Unsupported> {
    route(world, lot, cache, request, Destination::Goal)
}

fn route<W: ComponentWorld>(
    world: &W,
    lot: &LotConnectivity,
    cache: &mut PortalCheckCache,
    request: Query<'_>,
    destination: Destination,
) -> Result<Outcome, Unsupported> {
    let area = world.area(request.start)?;
    prepare(world, lot, area, cache)?;
    let original = cache.flags;
    let result = (|| {
        let mut current = request.start;
        loop {
            let Some(probe) = probe_start(world, cache, request, area, current, destination)?
            else {
                return Ok(Outcome::failed(1));
            };
            let result = attempt(world, cache, request, area, probe, destination)?;
            if result.status == 0 || cache.flags & RELAXED != 0 {
                return Ok(result);
            }
            cache.flags |= RELAXED;
            if open(world, cache, probe)? {
                return Ok(result);
            }
            current = probe;
        }
    })();
    cache.flags = original;
    result
}

impl<W: ComponentWorld> ComponentSearch for W {
    fn find_component(
        &self,
        cache: &mut PortalCheckCache,
        lot: &LotConnectivity,
        point: NodePoint,
        nearest: NodePoint,
        size: f32,
        records: &[PortalGoal],
        flag: bool,
    ) -> Result<Option<usize>, Unsupported> {
        self.configure(cache);
        let result = search(
            self,
            lot,
            cache,
            Query {
                start: point,
                focus: nearest,
                weight: size,
                goals: records,
                any_area: false,
                strict: flag,
            },
        )?;
        Ok((result.status == 0).then_some(result.index))
    }
}

#[cfg(test)]
mod tests;
