//! Contacts of particles and metaparticles. Building surfaces bind to one
//! storey. Placed planes and spheres live in the effect coordinate system,
//! even off a lot. The terrain is asked under every step. The snow and water
//! surfaces only set the height at which a particle is born.

use std::{collections::HashMap, sync::Arc};

use anyhow::{ensure, Context as _, Result};
use oh_formats::{swarm::Surface, types};
use oh_world::particles::{ParticlePose, ParticleRandom};

use super::{
    emitter::Plane,
    graph::{from_swarm, Host},
    meta::{rotate, split, transform_point, Frame},
    parameters::local_point,
};
use crate::{
    lot_walls::STOREY,
    route_search::height::foundation::Deck,
    save_handles::{puddle_lot, PuddleLot},
    scene_ray::{FloorLot, WallBox},
};

pub(super) const PLANE_SURFACE: u64 = 0x8e88_fab0;
pub(super) const WALL_SURFACE: u64 = 0x058b_6f45;
pub(super) const LEVEL_FLOOR_SURFACE: u64 = 0x058b_9734;

/// The ground with the snow on it. It neither stops nor kills particles.
pub(super) const SNOW_SURFACE: u64 = 0xd567_204e;

/// The level water below the emitter.
pub(super) const WATER_SURFACE: u64 = 0x0db6_3d03;

/// The floor of the ground storey on a lot and the terrain elsewhere.
pub(super) const TERRAIN_SURFACE: u64 = 0x0e2a_3a26;

/// A ball given by its centre and the first number of its second point.
pub(super) const SPHERE_SURFACE: u64 = 0xce9f_4d94;

pub(super) const SURFACE_COLLIDES: u32 = 1;
/// A sphere lies where the component was at its first update. Without this
/// bit its centre is a point of the coordinate system of the particles.
const SURFACE_FOLLOWS: u32 = 1 << 6;
/// Any of these places a particle on the surface at its birth.
const SURFACE_PLACES: u32 = 0x0e;

pub(super) fn supported_ground(surface: &Surface) -> bool {
    matches!(surface.id, SNOW_SURFACE | WATER_SURFACE)
        && surface.points.len() <= 1
        && surface.flags & !(SURFACE_COLLIDES | SURFACE_PLACES) == 0
}

/// A surface that stops particles and can be tested as authored. Only the
/// terrain has negative radii, which let a body sink in.
pub(super) fn supported_contact(surface: &Surface) -> bool {
    match surface.id {
        WALL_SURFACE | LEVEL_FLOOR_SURFACE => supported_storey(surface),
        PLANE_SURFACE => {
            surface.points.len() == 3
                && surface.flags == SURFACE_COLLIDES
                && surface.collision_radius >= 0.
        }
        SPHERE_SURFACE => {
            surface.points.len() == 2
                && surface.flags & !(SURFACE_COLLIDES | SURFACE_FOLLOWS) == 0
                && surface.collision_radius >= 0.
        }
        TERRAIN_SURFACE => surface.points.is_empty() && surface.flags == SURFACE_COLLIDES,
        _ => false,
    }
}

/// Says once per reason that a particle did not find its ground: it is not
/// born, or passes through the terrain.
pub(super) fn report_groundless(error: &anyhow::Error) {
    static REPORTED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let reason = format!("{error:#}");
    let mut reported = REPORTED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !reported.contains(&reason) {
        eprintln!("SWARM_GROUND unknown to particles: {reason}");
        reported.push(reason);
    }
}

/// Puts a newborn particle on the ground below it or on the water that its
/// emitter found at its first update. The frame may move and scale the
/// particles; a turned one has no known ground.
pub(super) fn place_on_ground(
    surfaces: &[Surface],
    water: Option<f32>,
    frame: &Frame,
    position: &mut [f32; 3],
    host: &dyn Host,
) -> Result<()> {
    for surface in surfaces {
        if supported_ground(surface) && surface.flags & SURFACE_PLACES != 0 {
            let scale = frame.pose[1][1];
            ensure!(
                scale > 0.
                    && (0..3).all(|row| {
                        (0..3).all(|column| {
                            frame.pose[row][column] == if row == column { scale } else { 0. }
                        })
                    }),
                "unsupported snow or water surface in a turned frame"
            );
            let level = if surface.id == WATER_SURFACE {
                water.context("unresolved Swarm water")?
            } else {
                host.snow_ground(world_point(&frame.pose, *position))?
            };
            let lift = surface.points.first().map_or(0., |point| point[0]);
            position[2] = (level + lift - frame.pose[1][3]) / scale;
        }
    }
    Ok(())
}

/// The world image of a point in the Swarm basis of a frame.
pub(super) fn world_point(pose: &ParticlePose, [x, y, z]: [f32; 3]) -> [f32; 3] {
    transform_point(pose, [-x, z, y])
}

/// A storey binding can be present with its collision response disabled.
pub(super) fn supported_storey(surface: &Surface) -> bool {
    (surface.id == WALL_SURFACE && surface.points.is_empty()
        || surface.id == LEVEL_FLOOR_SURFACE && surface.points.len() <= 1)
        && surface.flags & !SURFACE_COLLIDES == 0
}

pub(super) struct Building {
    floors: PuddleLot,
    deck: Deck,
    walls: Walls,
}

/// The walls of a lot, found by the unit cells of the floor plan they touch.
struct Walls {
    list: Vec<WallBox>,
    /// By level and cell, in the order of the list.
    cells: HashMap<[i32; 3], Vec<usize>>,
}

impl Walls {
    /// A step longer than this many cells looks at every wall.
    const MAX_CELLS: i64 = 16;

    fn new(list: Vec<WallBox>) -> Self {
        let mut cells = HashMap::<_, Vec<_>>::new();
        for (index, wall) in list.iter().enumerate() {
            let [low, high] = touched_cells(wall.a, wall.b);
            for x in low[0]..=high[0] {
                for z in low[1]..=high[1] {
                    cells.entry([wall.level, x, z]).or_default().push(index);
                }
            }
        }
        Self { list, cells }
    }

    /// The normal of the first wall in the list that a step crosses.
    fn crossed(&self, level: i32, from: [f32; 2], to: [f32; 2]) -> Option<[f32; 2]> {
        let [low, high] = touched_cells(from, to);
        let side = |i: usize| i64::from(high[i]) - i64::from(low[i]) + 1;
        if side(0).saturating_mul(side(1)) > Self::MAX_CELLS {
            return self.crossed_of_all(level, from, to);
        }
        let mut first: Option<(usize, [f32; 2])> = None;
        for x in low[0]..=high[0] {
            for z in low[1]..=high[1] {
                for &index in self.cells.get(&[level, x, z]).into_iter().flatten() {
                    if first.is_some_and(|(found, _)| found <= index) {
                        break;
                    }
                    let wall = &self.list[index];
                    if let Some(normal) = crossed(from, to, wall.a, wall.b) {
                        first = Some((index, normal));
                    }
                }
            }
        }
        first.map(|(_, normal)| normal)
    }

    fn crossed_of_all(&self, level: i32, from: [f32; 2], to: [f32; 2]) -> Option<[f32; 2]> {
        self.list
            .iter()
            .filter(|wall| wall.level == level)
            .find_map(|wall| crossed(from, to, wall.a, wall.b))
    }
}

/// The lowest and highest cell of the box around a segment. The margin covers
/// the rounding of the crossing test.
fn touched_cells(a: [f32; 2], b: [f32; 2]) -> [[i32; 2]; 2] {
    const MARGIN: f32 = 1e-3;
    [
        std::array::from_fn(|i| (a[i].min(b[i]) - MARGIN).floor() as i32),
        std::array::from_fn(|i| (a[i].max(b[i]) + MARGIN).floor() as i32),
    ]
}

impl Building {
    pub(super) fn read(package: Arc<oh_dbpf::Package>, lot: u64) -> Result<Option<Self>> {
        let Some(floors) = puddle_lot(package.clone(), lot, None)? else {
            return Ok(None);
        };
        let deck = Deck::read(
            &package,
            lot,
            floors.dimensions(),
            floors.levels(),
            floors.version,
        );
        let walls = if package
            .entries()
            .iter()
            .any(|entry| entry.tgi.type_id == types::LOT_WALL && entry.tgi.instance == lot)
        {
            floors.wall_boxes(&mut Default::default())?
        } else {
            Vec::new()
        };
        Ok(Some(Self {
            floors,
            deck,
            walls: Walls::new(walls),
        }))
    }

    fn local(&self, world: [f32; 3]) -> [f32; 2] {
        let (origin, heading) = self.floors.frame();
        let (sin, cos) = heading.sin_cos();
        let x = world[0] - origin[0];
        let z = world[2] - origin[2];
        [cos * x - sin * z, sin * x + cos * z]
    }

    fn height(&self, level: i32, point: [f32; 2]) -> Result<Option<f32>> {
        let Some(y) = self.floors.floor(level, point) else {
            return Ok(None);
        };
        let raised = self
            .deck
            .fountain(point, level)
            .map_err(|_| anyhow::anyhow!("unresolved Swarm foundation"))?;
        let base = (y + f64::from(self.floors.frame().0[1])) as f32;
        Ok(Some(if raised { base + 0.1875 } else { base }))
    }

    fn level(&self, world: [f32; 3]) -> Result<Option<i32>> {
        let local = self.local(world);
        let [low, high] = self.floors.levels();
        for level in (low..=high).rev() {
            if let Some(floor) = self.height(level, local)? {
                if world[1] >= floor && world[1] < floor + STOREY {
                    return Ok(Some(level));
                }
            }
        }
        Ok(None)
    }

    fn level_hit(&self, level: i32, end: [f32; 3], lift: f32) -> Result<Option<[f32; 3]>> {
        let local = self.local(end);
        let Some(floor) = self.height(level, local)? else {
            return Ok(None);
        };
        let tile = local.map(|v| v.floor() as i32);
        if end[1] < floor && self.floors.has_floor(level, tile, sector(local)) {
            return Ok(Some([0., 1., 0.]));
        }
        let above = if lift != 0. {
            end[1] > floor + lift
        } else {
            end[1] > floor + STOREY
                && (0..4).any(|i| self.floors.has_floor(level + 1, tile, 1 << i))
        };
        Ok(above.then_some([0., -1., 0.]))
    }

    fn edge_hit(&self, level: i32, start: [f32; 3], end: [f32; 3]) -> Option<[f32; 3]> {
        let from = self.local(start);
        let to = self.local(end);
        let [x, z] = self.walls.crossed(level, from, to)?;
        let (sin, cos) = self.floors.frame().1.sin_cos();
        Some([cos * x + sin * z, 0., -sin * x + cos * z])
    }
}

/// Select the nearer edge. Diagonal ties belong to the Z edge.
fn sector([x, z]: [f32; 2]) -> u8 {
    let [x, z] = [x.fract() - 0.5, z.fract() - 0.5];
    if x.abs() > z.abs() {
        if x > 0. {
            2
        } else {
            8
        }
    } else if z > 0. {
        4
    } else {
        1
    }
}

fn crossed(from: [f32; 2], to: [f32; 2], a: [f32; 2], b: [f32; 2]) -> Option<[f32; 2]> {
    let edge = [b[0] - a[0], b[1] - a[1]];
    let motion = [to[0] - from[0], to[1] - from[1]];
    let offset = [from[0] - a[0], from[1] - a[1]];
    let cross = |p: [f32; 2], q: [f32; 2]| p[0] * q[1] - p[1] * q[0];
    let det = cross(edge, motion);
    if det == 0.
        || !(0. ..=1.).contains(&(cross(offset, motion) / det))
        || !(0. ..=1.).contains(&(cross(offset, edge) / det))
    {
        return None;
    }
    let length = (edge[0] * edge[0] + edge[1] * edge[1]).sqrt();
    Some([-edge[1] / length, edge[0] / length])
}

/// A ball that keeps particles outside.
struct Sphere {
    centre: [f32; 3],
    radius: f32,
    /// The component at its first update, if the ball belongs to it.
    local: Option<ParticlePose>,
}

impl Sphere {
    fn new(surface: &Surface, frame: &Frame) -> Self {
        Self {
            centre: surface.points[0],
            radius: surface.points[1][0],
            local: (surface.flags & SURFACE_FOLLOWS != 0).then_some(frame.local),
        }
    }

    /// Moves a particle that is inside to the skin of the ball. `reach` is its
    /// own radius, in the units of the ball. Returns the outward normal.
    fn contact(&self, position: &mut [f32; 3], reach: f32) -> Option<[f32; 3]> {
        let inside = match &self.local {
            Some(local) => local_point(local, *position),
            None => *position,
        };
        let mut offset: [f32; 3] = std::array::from_fn(|i| inside[i] - self.centre[i]);
        // A particle in the very centre leaves upwards.
        offset[2] += 1e-6;
        let distance = offset.iter().map(|v| v * v).sum::<f32>().sqrt();
        let reach = self.radius + reach;
        if reach <= distance {
            return None;
        }
        let normal = offset.map(|v| v / distance);
        let skin = std::array::from_fn(|i| self.centre[i] + normal[i] * reach);
        match &self.local {
            Some(local) => {
                *position = transform_point(local, skin);
                Some(rotate(&split(local).0, normal))
            }
            None => {
                *position = skin;
                Some(normal)
            }
        }
    }
}

/// A surface with a place of its own in the effect.
enum Shape {
    Plane(Plane),
    Sphere(Sphere),
}

/// One substep of a particle: where it came from and what it carries on.
pub(super) struct Substep<'a> {
    pub(super) from: [f32; 3],
    pub(super) position: &'a mut [f32; 3],
    pub(super) velocity: &'a mut [f32; 3],
    /// The drawn size, which scales the authored radius.
    pub(super) size: f32,
}

pub(super) struct Surfaces {
    /// By surface; empty for those that have no shape.
    shapes: Vec<Option<Shape>>,
    water: Option<f32>,
    building: Option<(Arc<Building>, i32)>,
    /// The frame of the particles at the last update.
    pose: ParticlePose,
}

impl Surfaces {
    pub(super) fn resolve(
        frame: &Frame,
        surfaces: &[Surface],
        host: &mut dyn Host,
    ) -> Result<Self> {
        let origin = world_point(&frame.pose, frame.local.map(|row| row[3]));
        let mut building = None;
        if surfaces.iter().any(supported_storey) {
            let lot = host.lot_at(origin)?;
            if lot != 0 {
                building = host.building(lot)?;
            }
        }
        let mut contacts = Self::register(frame.pose, origin, building)?;
        contacts.shapes = surfaces
            .iter()
            .map(|s| match s.id {
                PLANE_SURFACE => Some(Shape::Plane(Plane::new(s, frame))),
                SPHERE_SURFACE => Some(Shape::Sphere(Sphere::new(s, frame))),
                _ => None,
            })
            .collect();
        if surfaces.iter().any(|s| s.id == WATER_SURFACE) {
            contacts.water = host
                .water_height(origin)
                .map_err(|error| report_groundless(&error))
                .ok();
        }
        Ok(contacts)
    }

    /// The size of an LOD band can move the frame after the storey was found.
    pub(super) fn follow(&mut self, frame: &Frame) {
        self.pose = frame.pose;
    }

    /// The height of the water below the emitter at its first update.
    pub(super) fn water(&self) -> Option<f32> {
        self.water
    }

    fn register(
        pose: ParticlePose,
        origin: [f32; 3],
        building: Option<Arc<Building>>,
    ) -> Result<Self> {
        let building = match building {
            Some(lot) => lot.level(origin)?.map(|level| (lot, level)),
            None => None,
        };
        Ok(Self {
            shapes: Vec::new(),
            water: None,
            building,
            pose,
        })
    }

    /// A storey contact rolls the step back; a quad, a ball and the terrain
    /// move the centre to the point of contact. The next surface sees the new
    /// position.
    pub(super) fn collide(
        &self,
        surfaces: &[Surface],
        step: Substep<'_>,
        rng: &mut ParticleRandom,
        host: &dyn Host,
    ) -> Result<Option<usize>> {
        let Substep {
            from,
            position,
            velocity,
            size,
        } = step;
        for (index, surface) in surfaces.iter().enumerate() {
            if surface.flags & SURFACE_COLLIDES == 0 || supported_ground(surface) {
                continue;
            }
            let contact = match self.shapes.get(index) {
                Some(Some(Shape::Plane(plane))) => plane.contact(from, position, size),
                Some(Some(Shape::Sphere(sphere))) => {
                    let radius = surface.collision_radius * size * split(&self.pose).1;
                    sphere.contact(position, radius)
                }
                _ if surface.id == TERRAIN_SURFACE => {
                    self.terrain_contact(surface, from, position, size, host)
                }
                _ => {
                    let hit = self.storey_hit(surface, from, *position, size)?;
                    if hit.is_some() {
                        *position = from;
                    }
                    hit
                }
            };
            let Some(normal) = contact else {
                continue;
            };
            let probability = surface.death_probability;
            if probability == 1. || probability != 0. && rng.unit() < f64::from(probability) {
                return Ok(Some(index));
            }
            reflect(velocity, normal, surface.bounce, surface.slide);
        }
        Ok(None)
    }

    fn storey_hit(
        &self,
        surface: &Surface,
        from: [f32; 3],
        position: [f32; 3],
        size: f32,
    ) -> Result<Option<[f32; 3]>> {
        let Some((building, level)) = &self.building else {
            return Ok(None);
        };
        let [start, end] = self.world_step(surface, from, position, size);
        let hit = if surface.id == WALL_SURFACE {
            building.edge_hit(*level, start, end)
        } else {
            let lift = surface.points.first().map_or(0., |p| p[0]);
            building.level_hit(*level, end, lift)?
        };
        Ok(hit.map(|normal| self.particle_normal(normal)))
    }

    /// The step in the world, longer by the radius of the particle.
    fn world_step(
        &self,
        surface: &Surface,
        from: [f32; 3],
        position: [f32; 3],
        size: f32,
    ) -> [[f32; 3]; 2] {
        let start = world_point(&self.pose, from);
        let mut end = world_point(&self.pose, position);
        let travel: [f32; 3] = std::array::from_fn(|i| end[i] - start[i]);
        if travel.iter().any(|v| v.abs() > f32::EPSILON) {
            let length = travel.iter().map(|v| v * v).sum::<f32>().sqrt();
            let radius = surface.collision_radius * size * split(&self.pose).1;
            end = std::array::from_fn(|i| end[i] + travel[i] / length * radius);
        }
        [start, end]
    }

    /// A world direction in the basis of the particles.
    fn particle_normal(&self, normal: [f32; 3]) -> [f32; 3] {
        let (rotation, _) = split(&self.pose);
        let axis = |i: usize| (0..3).map(|j| rotation[j][i] * normal[j]).sum::<f32>();
        [-axis(0), axis(2), axis(1)]
    }

    /// Stops a step that ends below the ground of its start. The particle goes
    /// to the point where the way meets the ground, which is level over a
    /// short step and a straight line between its two ends over a longer one.
    /// Its velocity turns about the vertical whatever the slope.
    fn terrain_contact(
        &self,
        surface: &Surface,
        from: [f32; 3],
        position: &mut [f32; 3],
        size: f32,
        host: &dyn Host,
    ) -> Option<[f32; 3]> {
        const LEVEL_STEP: f32 = 0.1;
        let ground = |point: [f32; 3]| {
            host.terrain_height(point)
                .map_err(|error| report_groundless(&error))
                .ok()
        };
        let [start, end] = self.world_step(surface, from, *position, size);
        let below = ground(start)?;
        if below <= end[1] {
            return None;
        }
        let across = [end[0] - start[0], end[2] - start[2]];
        let gap = start[1] - below;
        // How much of the gap the whole step closes.
        let closed = if across[0] * across[0] + across[1] * across[1] < LEVEL_STEP * LEVEL_STEP {
            start[1] - end[1]
        } else {
            gap - (end[1] - ground(end)?)
        };
        *position = if closed.abs() <= f32::EPSILON {
            from
        } else {
            let share = gap / closed;
            let [x, y, z]: [f32; 3] =
                std::array::from_fn(|i| start[i] + (end[i] - start[i]) * share);
            local_point(&from_swarm(self.pose), [-x, z, y])
        };
        Some(self.particle_normal([0., 1., 0.]))
    }
}

fn reflect(velocity: &mut [f32; 3], normal: [f32; 3], bounce: f32, slide: f32) {
    let projection = velocity[0] * normal[0] + velocity[1] * normal[1] + velocity[2] * normal[2];
    for i in 0..3 {
        let perpendicular = projection * normal[i];
        let tangent = velocity[i] - perpendicular;
        velocity[i] -= perpendicular * (1. + bounce) + tangent * (1. - slide);
    }
}

#[cfg(test)]
pub(super) mod tests;
