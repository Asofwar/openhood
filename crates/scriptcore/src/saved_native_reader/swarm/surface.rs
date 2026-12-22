//! Metaparticle contacts. Building surfaces bind to one storey. Placed
//! planes instead live in the effect coordinate system, even off a lot. The
//! snow surface only sets the height at which a particle is born.

use std::sync::Arc;

use anyhow::{ensure, Result};
use oh_formats::{swarm::Surface, types};
use oh_world::particles::{ParticlePose, ParticleRandom};

use super::{
    emitter::Plane,
    graph::Host,
    meta::{split, transform_point, Frame},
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

pub(super) const SURFACE_COLLIDES: u32 = 1;
/// Any of these places a particle on the surface at its birth.
const SURFACE_PLACES: u32 = 0x0e;

pub(super) fn supported_snow(surface: &Surface) -> bool {
    surface.id == SNOW_SURFACE
        && surface.points.len() <= 1
        && surface.flags & !(SURFACE_COLLIDES | SURFACE_PLACES) == 0
}

/// Says once per reason that particles are not born for want of a ground.
pub(super) fn report_groundless(error: &anyhow::Error) {
    static REPORTED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let reason = format!("{error:#}");
    let mut reported = REPORTED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !reported.contains(&reason) {
        eprintln!("SWARM_GROUND particles left out: {reason}");
        reported.push(reason);
    }
}

/// Puts a newborn particle on the ground below it. Particles live in world
/// coordinates here; a moving frame has no known ground.
pub(super) fn place_on_ground(
    surfaces: &[Surface],
    frame: &Frame,
    position: &mut [f32; 3],
    host: &dyn Host,
) -> Result<()> {
    for surface in surfaces {
        if surface.id == SNOW_SURFACE && surface.flags & SURFACE_PLACES != 0 {
            ensure!(
                frame.pose == super::graph::IDENTITY,
                "unsupported snow surface in a moving frame"
            );
            let [x, y, z] = *position;
            let lift = surface.points.first().map_or(0., |point| point[0]);
            position[2] = host.snow_ground([-x, z, y])? + lift;
        }
    }
    Ok(())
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
    walls: Vec<WallBox>,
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
            walls,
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
        let [x, z] = self
            .walls
            .iter()
            .filter(|wall| wall.level == level)
            .find_map(|wall| crossed(from, to, wall.a, wall.b))?;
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

pub(super) struct Surfaces {
    planes: Vec<Option<Plane>>,
    building: Option<(Arc<Building>, i32)>,
    owner: ParticlePose,
    scale: f32,
}

impl Surfaces {
    pub(super) fn resolve(
        frame: &Frame,
        surfaces: &[Surface],
        host: &mut dyn Host,
    ) -> Result<Self> {
        let [x, y, z] = frame.local.map(|row| row[3]);
        let origin = [
            frame.pose[0][3] - x,
            frame.pose[1][3] + z,
            frame.pose[2][3] + y,
        ];
        let mut building = None;
        if surfaces
            .iter()
            .any(|s| !matches!(s.id, PLANE_SURFACE | SNOW_SURFACE))
        {
            let lot = host.lot_at(origin)?;
            if lot != 0 {
                building = host.building(lot)?;
            }
        }
        let mut contacts = Self::register(frame.pose, origin, building)?;
        contacts.planes = surfaces
            .iter()
            .map(|s| (s.id == PLANE_SURFACE).then(|| Plane::new(s, frame)))
            .collect();
        Ok(contacts)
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
        let (rotation, scale) = split(&pose);
        let owner =
            std::array::from_fn(|i| [rotation[i][0], rotation[i][1], rotation[i][2], pose[i][3]]);
        Ok(Self {
            planes: Vec::new(),
            building,
            owner,
            scale,
        })
    }

    /// A storey contact rolls the step back; a quad moves the centre to
    /// the first point of contact. The next surface sees the new position.
    pub(super) fn collide(
        &self,
        surfaces: &[Surface],
        from: [f32; 3],
        position: &mut [f32; 3],
        velocity: &mut [f32; 3],
        size: f32,
        rng: &mut ParticleRandom,
    ) -> Result<Option<usize>> {
        for (index, surface) in surfaces.iter().enumerate() {
            if surface.flags & SURFACE_COLLIDES == 0 || surface.id == SNOW_SURFACE {
                continue;
            }
            let normal = if let Some(Some(plane)) = self.planes.get(index) {
                let Some(normal) = plane.contact(from, position, size) else {
                    continue;
                };
                normal
            } else {
                let Some(normal) = self.storey_hit(surface, from, *position, size)? else {
                    continue;
                };
                *position = from;
                normal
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
        let world = |[x, y, z]: [f32; 3]| transform_point(&self.owner, [-x, z, y]);
        let start = world(from);
        let mut end = world(position);
        let travel: [f32; 3] = std::array::from_fn(|i| end[i] - start[i]);
        if travel.iter().any(|v| v.abs() > f32::EPSILON) {
            let length = travel.iter().map(|v| v * v).sum::<f32>().sqrt();
            let radius = surface.collision_radius * size * self.scale;
            end = std::array::from_fn(|i| end[i] + travel[i] / length * radius);
        }
        let hit = if surface.id == WALL_SURFACE {
            building.edge_hit(*level, start, end)
        } else {
            let lift = surface.points.first().map_or(0., |p| p[0]);
            building.level_hit(*level, end, lift)?
        };
        Ok(hit.map(|normal| {
            let axis = |i: usize| (0..3).map(|j| self.owner[j][i] * normal[j]).sum::<f32>();
            [-axis(0), axis(2), axis(1)]
        }))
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
