//! Small artificial lots ten metres wide, with open space west of x = 0.

use std::cell::RefCell;

use super::*;
use crate::route_search::world_lot::LotView;

type Segment = ([f32; 2], [f32; 2], bool);
type Outside = (u32, [f32; 2], [f32; 2], f32, f32);
type Inside = (u64, PlanPoint, PlanPoint, bool);

#[derive(Default)]
pub(crate) struct World {
    pub(crate) special: bool,
    pub(crate) submerged: bool,
    pub(crate) houseboat: bool,
    pub(crate) sea: f32,
    pub(crate) pond: bool,
    pub(crate) surface: f32,
    pub(crate) pool_x: Option<f32>,
    pub(crate) bounds: [f32; 4],
    pub(crate) grid: Option<WorldGrid>,
    pub(crate) graph: Option<oh_formats::world_routing::Graph>,
    pub(crate) components: Option<Components>,
    pub(crate) forbidden: Vec<[f32; 2]>,
    pub(crate) locked: BTreeSet<Waypoint>,
    pub(crate) roots: std::collections::BTreeMap<Waypoint, u32>,
    pub(crate) asked: RefCell<Vec<Waypoint>>,
    pub(crate) reachable: Vec<(PlanPoint, u32)>,
    pub(crate) probes: RefCell<Vec<(PlanPoint, bool)>>,
    pub(crate) gates: std::collections::BTreeMap<u64, LotExits>,
    pub(crate) centres: std::collections::BTreeMap<u64, Waypoint>,
    pub(crate) keys: Vec<([f32; 2], Waypoint)>,
    pub(crate) choices: RefCell<Vec<(u64, u32)>>,
    pub(crate) visits: RefCell<Vec<([f32; 2], u32)>>,
    pub(crate) additions: RefCell<Vec<Vec<u32>>>,
    pub(crate) append_ok: bool,
    pub(crate) enabled: bool,
    pub(crate) blocked: Option<bool>,
    pub(crate) heights: RefCell<Vec<(PlanPoint, Height)>>,
    pub(crate) waters: RefCell<Vec<PlanPoint>>,
    pub(crate) segments: RefCell<Vec<Segment>>,
    pub(crate) lots: Vec<LotView>,
    pub(crate) outside: RefCell<Vec<Outside>>,
    pub(crate) inside: RefCell<Vec<Inside>>,
    pub(crate) world_clear: bool,
    pub(crate) lot_clear: bool,
    pub(crate) portal: RefCell<Option<PortalPlan>>,
    pub(crate) legs: RefCell<std::collections::VecDeque<PortalPlan>>,
    pub(crate) requests: RefCell<Vec<(u64, PlanPoint, PlanPoint, f32)>>,
    pub(crate) processed: RefCell<Vec<(u32, u32, bool)>>,
    pub(crate) reject_processed: bool,
    pub(crate) analyzed: RefCell<Vec<(u32, u32)>>,
    pub(crate) passages: RefCell<Vec<u64>>,
}

impl PathWorld for World {
    fn lot(&self, point: PlanPoint) -> Result<Option<Lot>, Unsupported> {
        Ok((point.x >= 0.0).then(|| Lot {
            id: 1 + (point.x / 10.0) as u64,
            special: self.special,
            submerged: self.submerged,
            houseboat: self.houseboat,
        }))
    }
    fn height(&self, point: PlanPoint, kind: Height) -> Result<f32, Unsupported> {
        self.heights.borrow_mut().push((point, kind));
        Ok(match kind {
            Height::Ground => 0.0,
            Height::Surface => 1.0 + 3.0 * point.level as f32,
            Height::OffLevel => self.surface,
        })
    }
    fn water_at(&self, point: PlanPoint) -> Result<bool, Unsupported> {
        self.waters.borrow_mut().push(point);
        Ok(self.pond)
    }
    fn water_wall(&self, _lot: u64, at: PlanPoint) -> Result<bool, Unsupported> {
        Ok(self.pool_x == Some(at.x))
    }
    fn sea_level(&self) -> f32 {
        self.sea
    }
    fn grid(&self) -> Result<Option<Grid<'_>>, Unsupported> {
        Ok(self.grid.as_ref().map(|cells| Grid {
            bounds: self.bounds,
            cells,
        }))
    }
    fn world_enabled(&self) -> bool {
        self.enabled
    }
    fn graph(&self) -> Result<&oh_formats::world_routing::Graph, Unsupported> {
        self.graph.as_ref().ok_or(Unsupported)
    }
    fn components(&self) -> Result<&Components, Unsupported> {
        self.components.as_ref().ok_or(Unsupported)
    }
    fn waypoint_allowed(&self, point: [f32; 2]) -> Result<bool, Unsupported> {
        Ok(!self.forbidden.contains(&point))
    }
    fn waypoint_blocked(&self, key: Waypoint) -> Result<bool, Unsupported> {
        Ok(self.locked.contains(&key) || links::vertex(self, key)?.usage & 0x80 != 0)
    }
    fn point_rejection(&self, point: [f32; 2], _radius: f32) -> Result<u32, Unsupported> {
        Ok(if self.forbidden.contains(&point) {
            4
        } else {
            0
        })
    }
    fn exit_root(&self, key: Waypoint) -> Result<u32, Unsupported> {
        self.asked.borrow_mut().push(key);
        Ok(self.roots.get(&key).copied().unwrap_or(u32::MAX))
    }
    fn exit_point(
        &self,
        _lot: u64,
        key: Waypoint,
        _world_space: bool,
    ) -> Result<Option<[f32; 2]>, Unsupported> {
        Ok(Some(super::super::lot_entry::waypoint_xz(links::vertex(
            self, key,
        )?)))
    }
    fn goal_clear(
        &self,
        _lot: u64,
        at: PlanPoint,
        _params: &PlanParams,
    ) -> Result<bool, Unsupported> {
        Ok(!self.forbidden.contains(&[at.x, at.z]))
    }
    fn postprocess(
        &self,
        _plan: &mut PathPlan,
        start: &StartRecord,
        goal: &GoalRecord,
        _flags: u32,
        adjust: bool,
        _params: &PlanParams,
    ) -> Result<bool, Unsupported> {
        self.processed
            .borrow_mut()
            .push((start.index, goal.index, adjust));
        Ok(!self.reject_processed)
    }
    fn portal_path(
        &self,
        lot: u64,
        call: &PlanCall<'_>,
        _output: PlanOutput,
    ) -> Result<PortalPlan, Unsupported> {
        self.requests
            .borrow_mut()
            .push((lot, start_point(call.starts[0]), call.goal, call.weight));
        self.legs
            .borrow_mut()
            .pop_front()
            .or_else(|| self.portal.borrow_mut().take())
            .ok_or(Unsupported)
    }
    fn internal_passages(
        &self,
        lot: u64,
        _params: &PlanParams,
        _plan: &mut PathPlan,
    ) -> Result<(), Unsupported> {
        self.passages.borrow_mut().push(lot);
        Ok(())
    }
    fn reached_exits(
        &self,
        _lot: u64,
        _params: &PlanParams,
        point: PlanPoint,
        strict: bool,
    ) -> Result<BTreeSet<u32>, Unsupported> {
        self.probes.borrow_mut().push((point, strict));
        Ok(self
            .reachable
            .iter()
            .filter_map(|(p, k)| (*p == point).then_some(*k))
            .collect())
    }
    /// The owner's build categories and whether it is the ocean portal owner.
    fn portal_object(&self, _object: u64) -> Result<Option<(u32, bool)>, Unsupported> {
        panic!("unexpected portal_object")
    }
    fn segment_blocked(
        &self,
        from: [f32; 2],
        to: [f32; 2],
        _params: &PlanParams,
        water: bool,
    ) -> Result<bool, Unsupported> {
        self.segments.borrow_mut().push((from, to, water));
        self.blocked.ok_or(Unsupported)
    }
    fn crossing(&self, from: [f32; 2], to: [f32; 2]) -> Result<Option<LotCrossing>, Unsupported> {
        crossing(&self.lots, from, to)
    }
    fn lot_ray(
        &self,
        lot: u64,
        from: PlanPoint,
        to: PlanPoint,
        _params: &PlanParams,
        permit_obstacles: bool,
    ) -> Result<bool, Unsupported> {
        self.inside
            .borrow_mut()
            .push((lot, from, to, permit_obstacles));
        Ok(self.lot_clear)
    }
    fn corridor_blocked(
        &self,
        _lot: u64,
        _from: PlanPoint,
        _to: PlanPoint,
        _radius: f32,
        _params: &PlanParams,
    ) -> Result<bool, Unsupported> {
        panic!("unexpected corridor_blocked")
    }
    fn world_ray(
        &self,
        mask: u32,
        from: [f32; 2],
        to: [f32; 2],
        step: f32,
        radius: f32,
        _params: &PlanParams,
    ) -> Result<bool, Unsupported> {
        self.outside
            .borrow_mut()
            .push((mask, from, to, step, radius));
        Ok(self.world_clear)
    }
    fn append_lot(
        &self,
        _call: &PlanCall<'_>,
        cells: &[u32],
        _endpoints: [[f32; 2]; 2],
        _plan: &mut PathPlan,
        _obstacles: Option<&mut Vec<PathObstacle>>,
    ) -> Result<bool, Unsupported> {
        self.additions.borrow_mut().push(cells.to_vec());
        Ok(self.append_ok)
    }
    fn lot_exits(
        &self,
        lot: Option<u64>,
        _from: PlanPoint,
        _to: PlanPoint,
        _reachable: &BTreeSet<u32>,
        _params: &PlanParams,
        options: u32,
    ) -> Result<LotExits, Unsupported> {
        let id = lot.ok_or(Unsupported)?;
        self.choices.borrow_mut().push((id, options));
        Ok(self.gates.get(&id).cloned().unwrap_or_default())
    }
    fn closest_wps(
        &self,
        sides: &mut [LotExits; 2],
        _points: [PlanPoint; 2],
        _params: &PlanParams,
        _options: [u32; 2],
        _flags: u32,
        side: usize,
    ) -> Result<Option<Waypoint>, Unsupported> {
        Ok(sides[side].exits.first().map(|e| e.waypoint))
    }
    fn same_component(&self, _points: [PlanPoint; 2]) -> Result<bool, Unsupported> {
        Ok(true)
    }
    fn lot_waypoint(&self, lot: u64) -> Result<Option<Waypoint>, Unsupported> {
        Ok(self.centres.get(&lot).copied())
    }
    #[allow(clippy::too_many_arguments)]
    fn waypoints(
        &self,
        from: [f32; 2],
        _to: [f32; 2],
        _lot: Option<u64>,
        _ignore_lot: bool,
        flags: u32,
        _params: &PlanParams,
        _skip_ray: bool,
        _limit: usize,
    ) -> Result<Vec<Waypoint>, Unsupported> {
        self.visits.borrow_mut().push((from, flags));
        Ok(self
            .keys
            .iter()
            .find_map(|(p, key)| (*p == from).then_some(*key))
            .into_iter()
            .collect())
    }
    fn analyze_streets(
        &self,
        _data: &mut PathPlan,
        flags: u32,
        mode: u32,
        _params: &PlanParams,
    ) -> Result<(), Unsupported> {
        self.analyzed.borrow_mut().push((flags, mode));
        Ok(())
    }
}

type Vertex<'a> = ([u8; 2], u16, &'a [(usize, u8)]);

pub(crate) fn network(vertices: &[Vertex<'_>]) -> World {
    use oh_formats::world_routing::{Edge, Graph, Node};
    let graph = Graph {
        dimensions: [1, 1],
        nodes: vertices
            .iter()
            .map(|&(point, usage, edges)| Node {
                tile: [0, 0],
                point,
                usage,
                edges: edges
                    .iter()
                    .map(|&(target, kind)| Edge { target, kind })
                    .collect(),
            })
            .collect(),
    };
    World {
        components: Some(Components::new(&graph)),
        graph: Some(graph),
        blocked: Some(false),
        ..Default::default()
    }
}
