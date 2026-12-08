use std::collections::BTreeMap;

use glam::{Vec2, Vec3};
use oh_world::lot::LotSpec;
use thiserror::Error;

mod geometry;
mod search;
use geometry::{Segment, Wall};

const MAX_SAMPLES: usize = 4_000_000;
const NO_EDGE: u8 = 0;
const NARROW: u8 = 1;
const CLEAR: u8 = 2;

/// Traversal dimensions in metres and maximum grade as rise divided by run.
#[derive(Clone, Copy, Debug)]
pub struct Agent {
    pub radius: f32,
    pub height: f32,
    pub max_slope: f32,
    pub max_step: f32,
    pub spacing: f32,
}

impl Default for Agent {
    fn default() -> Self {
        Self {
            radius: 0.30,
            height: 1.8,
            max_slope: 0.55,
            max_step: 0.20,
            spacing: 0.25,
        }
    }
}

/// A point in metres, named by the author ID of its level.
/// Without authored levels, the terrain is on level 0.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Location {
    pub level: u32,
    pub xz: [f32; 2],
}

impl Location {
    /// Places a point on an authored level.
    pub const fn new(level: u32, xz: [f32; 2]) -> Self {
        Self { level, xz }
    }
}

/// Allowed traversal direction of an authored connector.
#[derive(Clone, Copy, Debug)]
pub enum Direction {
    Forward,
    Both,
}

/// Walking surface between transition landings.
#[derive(Clone, Copy, Debug)]
pub enum TransitionSurface {
    Ramp,
    Stairs {
        treads: u16,
        landing: f32,
        width: f32,
    },
}

/// A straight authored stair or ramp connection between two supported points.
#[derive(Clone, Copy, Debug)]
pub struct Transition {
    pub id: u32,
    pub from: Location,
    pub to: Location,
    pub direction: Direction,
    /// Footprint of the stair or ramp itself, ignored only along its connector.
    pub through: Option<u32>,
    /// Support beneath the feet between landings.
    pub surface: TransitionSurface,
}

/// Axis-aligned world-space footprint of an obstacle on one level.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Footprint {
    pub level: u32,
    pub min: [f32; 2],
    pub max: [f32; 2],
}

/// Invalid lot or navigation geometry.
#[derive(Debug, Error)]
pub enum BuildError {
    #[error("invalid lot: {0}")]
    Lot(#[source] anyhow::Error),
    #[error("invalid navigation agent profile")]
    Agent,
    #[error("lot exceeds the navigation sample budget")]
    Budget,
    #[error("invalid or duplicate transition {0}")]
    Transition(u32),
    #[error("invalid or duplicate obstacle {0}")]
    Obstacle(u32),
}

/// Reason why a requested route could not be found.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RouteError {
    #[error("endpoint or approach list is invalid")]
    InvalidEndpoint,
    #[error("a door on a possible route is too narrow for the agent")]
    NarrowOpening,
    #[error("no approach point is reachable")]
    Isolated,
}

/// A point of support in XYZ. The transition ID marks arrival at its landing.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Waypoint {
    pub level: u32,
    pub position: [f32; 3],
    pub transition: Option<u32>,
}

impl Waypoint {
    fn new(level: u32, point: Vec2, y: f32) -> Self {
        Self {
            level,
            position: [point.x, y, point.y],
            transition: None,
        }
    }

    fn xz(self) -> Vec2 {
        Vec2::new(self.position[0], self.position[2])
    }

    fn distance(self, other: Self) -> f32 {
        Vec3::from_array(self.position).distance(Vec3::from_array(other.position))
    }
}

/// Route in travel order with exact endpoints and explicit transition landings.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Route(Vec<Waypoint>);

impl Route {
    /// Returns the points followed by the locomotion system.
    pub fn waypoints(&self) -> &[Waypoint] {
        &self.0
    }
}

#[derive(Clone, Copy, Default)]
struct Edge {
    access: u8,
    obstructed: bool,
}

#[derive(Clone, Copy, Default)]
struct Node {
    support: Option<Support>,
    outgoing: [Edge; 2],
}

#[derive(Clone, Copy)]
struct Support {
    height: f32,
    floor: bool,
}

struct Level {
    id: u32,
    elevation: f32,
    floor: Vec<bool>,
    walls: Vec<Wall>,
}

struct Link {
    id: Option<u32>,
    access: u8,
    through: Option<u32>,
    surface: TransitionSurface,
    from: Waypoint,
    to: Waypoint,
    from_node: usize,
    to_node: usize,
}

/// Navigation lattice, static wall clearance and locally refreshed obstacle links.
pub struct Navigation {
    lot: LotSpec,
    agent: Agent,
    spacing: f32,
    dimensions: [usize; 2],
    area: usize,
    levels: Vec<Level>,
    ground: usize,
    nodes: Vec<Node>,
    links: Vec<Link>,
    departures: BTreeMap<usize, Vec<usize>>,
    obstacles: BTreeMap<u32, Footprint>,
    revision: u64,
}

impl Navigation {
    /// Removes short lattice detours while preserving supported lines and exact transition endpoints.
    pub(crate) fn smooth_route(&self, route: Route) -> Route {
        let original = route.waypoints();
        let mut points = vec![original[0]];
        let mut start = 0;
        while start + 1 < original.len() {
            let a = original[start];
            let mut best = start + 1;
            if let Some(level) = self.level(a.level) {
                let candidates = original.iter().enumerate().skip(start + 1).take(16);
                for (index, &b) in candidates {
                    if b.transition.is_some() || a.level != b.level {
                        break;
                    }
                    if index == start + 1 {
                        continue;
                    }
                    let line = Segment(a.xz(), b.xz());
                    let start_support = self.support(level, a.xz());
                    let end_support = self.support(level, b.xz());
                    if self.static_connection(level, a.xz(), b.xz(), start_support, end_support)
                        != CLEAR
                        || self.obstructed(a.level, line)
                    {
                        continue;
                    }
                    let samples = (2. * a.xz().distance(b.xz()) / self.spacing).ceil() as u32;
                    if (1..samples).all(|sample| {
                        let f = sample as f32 / samples as f32;
                        let expected = a.position[1] + (b.position[1] - a.position[1]) * f;
                        self.support(level, a.xz().lerp(b.xz(), f))
                            .is_some_and(|support| (support.height - expected).abs() <= 0.025)
                    }) {
                        best = index;
                    }
                }
            }
            points.push(original[best]);
            start = best;
        }
        Route(points)
    }

    /// Builds the static graph from a validated lot plus authored transitions and footprints.
    pub fn build(
        lot: &LotSpec,
        agent: Agent,
        transitions: &[Transition],
        obstacles: &[(u32, Footprint)],
    ) -> Result<Self, BuildError> {
        lot.validate().map_err(BuildError::Lot)?;
        if ![
            agent.radius,
            agent.height,
            agent.max_slope,
            agent.max_step,
            agent.spacing,
        ]
        .into_iter()
        .all(|v| v.is_finite() && v >= 0.)
            || agent.radius == 0.
            || agent.height == 0.
            || agent.spacing == 0.
        {
            return Err(BuildError::Agent);
        }
        let divisions = (lot.cell_size / agent.spacing).ceil().max(1.) as usize;
        let dimensions = lot.size.map(|n| (n as usize).saturating_mul(divisions));
        let area = dimensions[0].saturating_mul(dimensions[1]);
        let count = area.saturating_mul(lot.levels.len().max(1));
        if count > MAX_SAMPLES {
            return Err(BuildError::Budget);
        }
        let spacing = lot.cell_size / divisions as f32;
        let mut levels: Vec<_> = lot
            .levels
            .iter()
            .map(|level| (level.id, level.elevation))
            .collect();
        if levels.is_empty() {
            levels.push((0, 0.));
        }
        levels.sort_unstable_by_key(|level| level.0);
        let ground = levels
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| a.1.total_cmp(&b.1))
            .expect("at least one level")
            .0;
        let levels = levels
            .into_iter()
            .map(|(id, elevation)| {
                let width = lot.size[0] as usize;
                let mut floor = vec![false; width * lot.size[1] as usize];
                for part in lot.floors.iter().filter(|part| part.level == id) {
                    for z in part.bounds.min[1] as usize..part.bounds.max[1] as usize {
                        let row = z * width;
                        floor[row + part.bounds.min[0] as usize..row + part.bounds.max[0] as usize]
                            .fill(true);
                    }
                }
                let mut walls: Vec<_> = lot.walls.iter().filter(|wall| wall.level == id).collect();
                walls.sort_unstable_by_key(|wall| wall.id);
                let walls = walls
                    .into_iter()
                    .map(|wall| Wall::new(wall, lot.cell_size, agent, spacing))
                    .collect();
                Level {
                    id,
                    elevation,
                    floor,
                    walls,
                }
            })
            .collect();

        let mut nav = Self {
            lot: lot.clone(),
            agent,
            spacing,
            dimensions,
            area,
            levels,
            ground,
            nodes: vec![Node::default(); count],
            links: Vec::new(),
            departures: BTreeMap::new(),
            obstacles: BTreeMap::new(),
            revision: 0,
        };
        for index in 0..count {
            nav.nodes[index].support = nav.support(index / area, nav.point(index));
        }
        for index in 0..count {
            for (axis, neighbour) in nav.positive_neighbours(index).into_iter().enumerate() {
                if let Some(to) = neighbour {
                    nav.nodes[index].outgoing[axis].access = nav.static_connection(
                        index / area,
                        nav.point(index),
                        nav.point(to),
                        nav.nodes[index].support,
                        nav.nodes[to].support,
                    );
                }
            }
        }
        nav.add_openings();
        let mut transitions = transitions.to_vec();
        transitions.sort_unstable_by_key(|transition| transition.id);
        let mut previous = None;
        for transition in transitions {
            if previous == Some(transition.id)
                || transition.from.level == transition.to.level
                || transition.through.is_some_and(|id| {
                    !obstacles.iter().any(|&(key, rect)| {
                        key == id
                            && (rect.level == transition.from.level
                                || rect.level == transition.to.level)
                    })
                })
            {
                return Err(BuildError::Transition(transition.id));
            }
            previous = Some(transition.id);
            let added = nav.add_link(
                Some(transition.id),
                transition.from,
                transition.to,
                CLEAR,
                transition.through,
                transition.surface,
            );
            if !added
                || (matches!(transition.direction, Direction::Both)
                    && !nav.add_link(
                        Some(transition.id),
                        transition.to,
                        transition.from,
                        CLEAR,
                        transition.through,
                        transition.surface,
                    ))
            {
                return Err(BuildError::Transition(transition.id));
            }
        }
        for &(id, footprint) in obstacles {
            if nav.obstacles.contains_key(&id) {
                return Err(BuildError::Obstacle(id));
            }
            nav.set_obstacle(id, Some(footprint))?;
        }
        Ok(nav)
    }

    /// Sets or removes a footprint and returns the number of grid edges whose obstruction changed.
    pub fn set_obstacle(
        &mut self,
        id: u32,
        footprint: Option<Footprint>,
    ) -> Result<usize, BuildError> {
        if let Some(rect) = footprint {
            let min = Vec2::from_array(rect.min);
            let max = Vec2::from_array(rect.max);
            if self.level(rect.level).is_none()
                || !min.is_finite()
                || !max.is_finite()
                || !min.cmplt(max).all()
            {
                return Err(BuildError::Obstacle(id));
            }
        }
        if self.obstacles.get(&id).copied() == footprint {
            return Ok(0);
        }
        let old = match footprint {
            Some(rect) => self.obstacles.insert(id, rect),
            None => self.obstacles.remove(&id),
        };
        self.revision = self.revision.wrapping_add(1);
        Ok(old
            .into_iter()
            .chain(footprint)
            .map(|rect| self.refresh(rect))
            .sum())
    }

    /// Changes whenever an obstacle is added, moved or removed.
    pub fn obstacle_revision(&self) -> u64 {
        self.revision
    }

    pub(crate) fn checkpoint_location(&self, location: Location) -> bool {
        let point = Vec2::from(location.xz);
        self.level(location.level).is_some()
            && point.is_finite()
            && point.cmpge(Vec2::ZERO).all()
            && point.cmple(self.extent()).all()
    }

    pub(crate) fn checkpoint_transition(&self, id: Option<u32>) -> bool {
        id.map_or(true, |id| self.transition_surface(id).is_some())
    }

    pub(crate) fn checkpoint_height(
        &self,
        location: Location,
        transition: Option<u32>,
        y: f32,
    ) -> bool {
        let height = transition
            .and_then(|id| self.transition_height(id, location.xz))
            .or_else(|| self.surface_height(location));
        height.is_some_and(|height| (height - y).abs() <= 1.)
    }

    /// Physical floor or terrain height below a point, including terrain too steep to navigate.
    pub fn surface_height(&self, location: Location) -> Option<f32> {
        let level = self.level(location.level)?;
        let point = Vec2::from_array(location.xz);
        if !point.is_finite() || !point.cmpge(Vec2::ZERO).all() || !point.cmple(self.extent()).all()
        {
            return None;
        }
        let [x, z] = (point / self.lot.cell_size).to_array().map(|n| n as usize);
        let [width, depth] = self.lot.size.map(|n| n as usize);
        if self.levels[level].floor[z.min(depth - 1) * width + x.min(width - 1)] {
            Some(self.levels[level].elevation)
        } else if level == self.ground {
            geometry::terrain(&self.lot, point, f32::INFINITY)
        } else {
            None
        }
    }

    /// Ramp or stair tread beneath a foot on the given transition, in world coordinates.
    pub fn transition_height(&self, id: u32, xz: [f32; 2]) -> Option<f32> {
        let point = Vec2::from_array(xz);
        let (low, high, surface) = self.transition_surface(id)?;
        let axis = high.xz() - low.xz();
        let length = axis.length();
        let unit = axis.try_normalize()?;
        let delta = point - low.xz();
        let along = delta.dot(unit);
        if !point.is_finite() || !(-0.5..=length + 0.5).contains(&along) {
            return None;
        }
        let t = along.clamp(0., length);
        let fraction = match surface {
            TransitionSurface::Ramp => t / length,
            TransitionSurface::Stairs {
                treads,
                landing,
                width,
            } => {
                if delta.perp_dot(unit).abs() > width * 0.5 {
                    return None;
                }
                let treads = f32::from(treads);
                (((t - landing).max(0.) * treads / (length - 2. * landing))
                    .ceil()
                    .min(treads))
                    / treads
            }
        };
        Some(low.position[1] + (high.position[1] - low.position[1]) * fraction)
    }

    pub(crate) fn tread_anchor(&self, id: u32, point: Vec2) -> Option<Vec2> {
        let (
            low,
            high,
            TransitionSurface::Stairs {
                treads,
                landing,
                width,
            },
        ) = self.transition_surface(id)?
        else {
            return None;
        };
        let axis = high.xz() - low.xz();
        let unit = axis.normalize();
        let delta = point - low.xz();
        let along = delta.dot(unit);
        let span = axis.length() - 2. * landing;
        if !((landing..landing + span).contains(&along) && delta.perp_dot(unit).abs() <= width / 2.)
        {
            return Some(point);
        }
        let depth = span / f32::from(treads);
        let tread = ((along - landing) / depth).floor();
        // Leave room for the toe before the next riser.
        Some(point + unit * (landing + (tread + 0.33) * depth - along))
    }

    fn transition_surface(&self, id: u32) -> Option<(Waypoint, Waypoint, TransitionSurface)> {
        let link = self.links.iter().find(|link| link.id == Some(id))?;
        let (low, high) = if link.from.position[1] <= link.to.position[1] {
            (link.from, link.to)
        } else {
            (link.to, link.from)
        };
        Some((low, high, link.surface))
    }

    /// Checks the route suffix beginning at the given waypoint against the current obstacles.
    pub fn route_is_open(&self, route: &Route, from: usize) -> bool {
        route
            .0
            .get(from..)
            .filter(|points| !points.is_empty())
            .is_some_and(|points| {
                let last = points[points.len() - 1];
                !self.obstructed(last.level, Segment(last.xz(), last.xz()))
                    && points.windows(2).all(|pair| {
                        let (a, b) = (pair[0], pair[1]);
                        if let Some(id) = b.transition {
                            self.links.iter().any(|link| {
                                link.id == Some(id)
                                    && link.from.position == a.position
                                    && link.from.level == a.level
                                    && link.to.position == b.position
                                    && link.to.level == b.level
                                    && !self.link_obstructed(link)
                            })
                        } else {
                            a.level == b.level && !self.obstructed(a.level, Segment(a.xz(), b.xz()))
                        }
                    })
            })
    }

    fn refresh(&mut self, rect: Footprint) -> usize {
        let level = self.level(rect.level).expect("obstacle level is validated");
        let min = Vec2::from_array(rect.min) - self.agent.radius - self.spacing;
        let max = Vec2::from_array(rect.max) + self.agent.radius + self.spacing;
        let [x0, z0] = self.grid(min);
        let [x1, z1] = self.grid(max);
        let mut changed = 0;
        for z in z0..=z1 {
            for x in x0..=x1 {
                let from = self.index(level, x, z);
                for (axis, neighbour) in self.positive_neighbours(from).into_iter().enumerate() {
                    if let Some(to) = neighbour {
                        let edge = self.nodes[from].outgoing[axis];
                        let obstructed = edge.access != NO_EDGE
                            && self
                                .obstructed(rect.level, Segment(self.point(from), self.point(to)));
                        self.nodes[from].outgoing[axis].obstructed = obstructed;
                        changed += usize::from(obstructed != edge.obstructed);
                    }
                }
            }
        }
        changed
    }

    fn obstructed(&self, level: u32, path: Segment) -> bool {
        self.obstacles
            .values()
            .any(|&rect| rect.level == level && path.intersects(rect, self.agent.radius))
    }

    fn add_openings(&mut self) {
        let mut openings = Vec::new();
        for level in &self.levels {
            for &Segment(a, b) in level.walls.iter().flat_map(|wall| &wall.openings) {
                let Some(normal) = (b - a).perp().try_normalize() else {
                    continue;
                };
                let normal = normal * (self.agent.radius + self.spacing);
                let center = a.midpoint(b);
                openings.push((
                    Location::new(level.id, (center - normal).to_array()),
                    Location::new(level.id, (center + normal).to_array()),
                ));
            }
        }
        for (a, b) in openings {
            let (Ok(Some((level, a_point, a_support))), Ok(Some((_, b_point, b_support)))) =
                (self.endpoint(a), self.endpoint(b))
            else {
                continue;
            };
            let access =
                self.static_connection(level, a_point, b_point, Some(a_support), Some(b_support));
            if access != NO_EDGE {
                self.add_link(None, a, b, access, None, TransitionSurface::Ramp);
                self.add_link(None, b, a, access, None, TransitionSurface::Ramp);
            }
        }
    }

    fn add_link(
        &mut self,
        id: Option<u32>,
        from: Location,
        to: Location,
        access: u8,
        through: Option<u32>,
        surface: TransitionSurface,
    ) -> bool {
        let attach = |location: Location| {
            let (level, point, support) = self.endpoint(location).ok()??;
            let node = self
                .anchors(level, point, support, access, false)
                .into_iter()
                .next()?;
            Some((Waypoint::new(location.level, point, support.height), node))
        };
        let (Some((from, from_node)), Some((to, to_node))) = (attach(from), attach(to)) else {
            return false;
        };
        if id.is_some() {
            let length = from.xz().distance(to.xz());
            let valid = match surface {
                TransitionSurface::Ramp => length > 0.,
                TransitionSurface::Stairs {
                    treads,
                    landing,
                    width,
                } => {
                    treads > 0
                        && landing.is_finite()
                        && landing >= 0.
                        && length > 2. * landing
                        && width.is_finite()
                        && width >= 2. * self.agent.radius
                }
            };
            if !valid {
                return false;
            }
        }
        if id.is_some()
            && [from_node / self.area, to_node / self.area]
                .into_iter()
                .any(|level| self.wall_blocks(level, Segment(from.xz(), to.xz()), false))
        {
            return false;
        }
        self.departures
            .entry(from_node)
            .or_default()
            .push(self.links.len());
        self.links.push(Link {
            id,
            access,
            through,
            surface,
            from,
            to,
            from_node,
            to_node,
        });
        true
    }

    fn link_obstructed(&self, link: &Link) -> bool {
        let a = link.from.xz();
        let b = link.to.xz();
        let middle = a.midpoint(b);
        let crosses = |level, segment: Segment| {
            self.obstacles.iter().any(|(&id, &rect)| {
                Some(id) != link.through
                    && rect.level == level
                    && segment.intersects(rect, self.agent.radius)
            })
        };
        self.obstructed(link.from.level, Segment(self.point(link.from_node), a))
            || self.obstructed(link.to.level, Segment(b, self.point(link.to_node)))
            || crosses(link.from.level, Segment(a, middle))
            || crosses(link.to.level, Segment(middle, b))
    }

    fn level(&self, id: u32) -> Option<usize> {
        self.levels.binary_search_by_key(&id, |level| level.id).ok()
    }

    fn extent(&self) -> Vec2 {
        Vec2::new(self.lot.size[0] as f32, self.lot.size[1] as f32) * self.lot.cell_size
    }

    fn index(&self, level: usize, x: usize, z: usize) -> usize {
        level * self.area + z * self.dimensions[0] + x
    }

    fn grid(&self, point: Vec2) -> [usize; 2] {
        let [x, z] = (point / self.spacing).to_array().map(|v| v as usize);
        [x.min(self.dimensions[0] - 1), z.min(self.dimensions[1] - 1)]
    }

    fn coordinate(&self, index: usize) -> [usize; 2] {
        let local = index % self.area;
        [local % self.dimensions[0], local / self.dimensions[0]]
    }

    fn point(&self, index: usize) -> Vec2 {
        let [x, z] = self.coordinate(index);
        Vec2::new(x as f32 + 0.5, z as f32 + 0.5) * self.spacing
    }

    fn positive_neighbours(&self, index: usize) -> [Option<usize>; 2] {
        let [x, z] = self.coordinate(index);
        [
            (x + 1 < self.dimensions[0]).then_some(index + 1),
            (z + 1 < self.dimensions[1]).then_some(index + self.dimensions[0]),
        ]
    }

    fn support(&self, level: usize, point: Vec2) -> Option<Support> {
        let r = self.agent.radius;
        if !point.cmpge(Vec2::splat(r)).all() || !point.cmple(self.extent() - r).all() {
            return None;
        }
        let cell = self.lot.cell_size;
        let to_cell = |position: Vec2| {
            let [x, z] = (position / cell).to_array().map(|v| v as usize);
            [
                x.min(self.lot.size[0] as usize - 1),
                z.min(self.lot.size[1] as usize - 1),
            ]
        };
        let floor = |x, z| self.levels[level].floor[z * self.lot.size[0] as usize + x];
        let [x, z] = to_cell(point);
        if level == self.ground && !floor(x, z) {
            return geometry::terrain(&self.lot, point, self.agent.max_slope).map(|height| {
                Support {
                    height,
                    floor: false,
                }
            });
        }
        if !floor(x, z) {
            return None;
        }
        if level != self.ground {
            let [x0, z0] = to_cell(point - r);
            let [x1, z1] = to_cell(point + r);
            for z in z0..=z1 {
                for x in x0..=x1 {
                    if !floor(x, z) {
                        let min = Vec2::new(x as f32, z as f32) * cell;
                        if point.distance_squared(point.clamp(min, min + cell)) < r * r {
                            return None;
                        }
                    }
                }
            }
        }
        Some(Support {
            height: self.levels[level].elevation,
            floor: true,
        })
    }

    fn static_connection(
        &self,
        level: usize,
        a: Vec2,
        b: Vec2,
        start: Option<Support>,
        end: Option<Support>,
    ) -> u8 {
        let (Some(mut previous), Some(end)) = (start, end) else {
            return NO_EDGE;
        };
        let distance = a.distance(b);
        let spans = ((2. * distance / self.spacing).ceil() as u32).max(2);
        let span_distance = distance / spans as f32;
        for i in 1..=spans {
            let next = if i == spans {
                end
            } else if let Some(support) = self.support(level, a.lerp(b, i as f32 / spans as f32)) {
                support
            } else {
                return NO_EDGE;
            };
            let limit = if previous.floor != next.floor {
                self.agent.max_step
            } else {
                self.agent.max_slope * span_distance
            };
            if (previous.height - next.height).abs() > limit + 1e-5 {
                return NO_EDGE;
            }
            previous = next;
        }
        let path = Segment(a, b);
        if !self.wall_blocks(level, path, false) {
            CLEAR
        } else if !self.wall_blocks(level, path, true) {
            NARROW
        } else {
            NO_EDGE
        }
    }

    fn wall_blocks(&self, level: usize, path: Segment, relaxed: bool) -> bool {
        self.levels[level].walls.iter().any(|wall| {
            let segments = if relaxed { &wall.relaxed } else { &wall.solid };
            segments
                .iter()
                .any(|&segment| path.near(segment, self.agent.radius))
        })
    }

    pub(crate) fn direct_connection(&self, a: Location, b: Location) -> bool {
        let (Ok(Some((level, a, first))), Ok(Some((other, b, second)))) =
            (self.endpoint(a), self.endpoint(b))
        else {
            return false;
        };
        level == other
            && self.static_connection(level, a, b, Some(first), Some(second)) == CLEAR
            && !self.obstructed(self.levels[level].id, Segment(a, b))
    }

    fn endpoint(&self, location: Location) -> Result<Option<(usize, Vec2, Support)>, RouteError> {
        let level = self
            .level(location.level)
            .ok_or(RouteError::InvalidEndpoint)?;
        let point = Vec2::from_array(location.xz);
        if !point.is_finite() || !point.cmpge(Vec2::ZERO).all() || !point.cmple(self.extent()).all()
        {
            return Err(RouteError::InvalidEndpoint);
        }
        Ok(self
            .support(level, point)
            .map(|support| (level, point, support)))
    }

    fn anchors(
        &self,
        level: usize,
        point: Vec2,
        support: Support,
        access: u8,
        obstacles: bool,
    ) -> Vec<usize> {
        let [x, z] = self.grid(point);
        let mut candidates = Vec::new();
        for z in z.saturating_sub(1)..=(z + 1).min(self.dimensions[1] - 1) {
            for x in x.saturating_sub(1)..=(x + 1).min(self.dimensions[0] - 1) {
                let node = self.index(level, x, z);
                let p = self.point(node);
                if self.static_connection(level, point, p, Some(support), self.nodes[node].support)
                    >= access
                    && (!obstacles || !self.obstructed(self.levels[level].id, Segment(point, p)))
                {
                    candidates.push(node);
                }
            }
        }
        candidates.sort_unstable_by(|&a, &b| {
            self.point(a)
                .distance_squared(point)
                .total_cmp(&self.point(b).distance_squared(point))
                .then(a.cmp(&b))
        });
        candidates
    }

    fn waypoint(&self, node: usize) -> Waypoint {
        Waypoint::new(
            self.levels[node / self.area].id,
            self.point(node),
            self.nodes[node]
                .support
                .expect("reachable node has support")
                .height,
        )
    }
}
