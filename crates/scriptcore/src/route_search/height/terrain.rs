//! Vertical and oblique ray tests against the world's collision blocks.

use crate::route_plan::Unsupported;
use anyhow::{ensure, Context};
use oh_dbpf::{Package, Tgi};
use oh_formats::{
    lot::{
        world_collision::{self, Chunk, Node},
        world_ground,
    },
    types,
    world_heightmap::WorldHeightmap,
};

type Vector = [f32; 3];

pub(crate) mod surface;

/// Immutable collision blocks of the mounted world, in row-major order.
#[derive(Default)]
pub(crate) struct Terrain {
    size: [usize; 2],
    max_height: u32,
    blocks: Vec<Block>,
    surface: Option<surface::Map>,
}

struct Block {
    chunk: Chunk,
    inverse: Vector,
    centre: Vector,
    radius: Vector,
}

#[derive(Clone, Copy)]
struct Hit {
    t: f32,
    normal: Vector,
}

impl Terrain {
    #[cfg(test)]
    pub(crate) fn read(
        saved: &Package,
        installed: &Package,
        map: &WorldHeightmap,
    ) -> anyhow::Result<Self> {
        Self::read_named(saved, installed, map, None)
    }

    /// Resolve whole blocks from the active package first, then the base world.
    pub(crate) fn read_named(
        saved: &Package,
        installed: &Package,
        map: &WorldHeightmap,
        world_name: Option<&str>,
    ) -> anyhow::Result<Self> {
        const SURFACE: Tgi = Tgi {
            type_id: types::LOT_TERRAIN_PAINT,
            group: 0,
            instance: 1,
        };
        let mut entries = std::collections::HashMap::new();
        for package in [installed, saved] {
            for entry in package.entries().iter().filter(|e| {
                e.tgi == SURFACE
                    || matches!(
                        e.tgi.type_id,
                        world_ground::TEXTURES
                            | types::WORLD_TERRAIN_COLLISION
                            | types::WORLD_TERRAIN_PAINT
                    )
            }) {
                entries.insert(entry.tgi, (package, entry));
            }
        }
        let resource = |key: Tgi| {
            let &(package, entry) = entries
                .get(&key)
                .with_context(|| format!("missing terrain resource {key}"))?;
            package
                .read(entry)
                .with_context(|| format!("read terrain resource {key}"))
        };
        let table_bytes = resource(Tgi {
            type_id: world_ground::TEXTURES,
            group: 0,
            instance: 1,
        })?;
        let table = world_ground::parse_layer_table(&table_bytes)?;
        let dims = table.size.map(|x| x as usize);
        ensure!(
            table.spacing == 1
                && map.spacing() == 1.
                && table.max_height > 0
                && dims.iter().all(|&x| x <= 65536 && x % 256 == 0)
                && map.dimensions() == dims.map(|x| x + 1),
            "misaligned world collision blocks"
        );
        let size = dims.map(|x| x / 256);
        let mut blocks = Vec::with_capacity(size[0] * size[1]);
        for z in 0..size[1] {
            for x in 0..size[0] {
                let key = Tgi {
                    type_id: types::WORLD_TERRAIN_COLLISION,
                    group: 1,
                    instance: ((z as u64) << 24) | ((x as u64) << 8),
                };
                let chunk = world_collision::parse(&resource(key)?)
                    .with_context(|| format!("parse terrain resource {key}"))?;
                blocks.push(Block::new(chunk));
            }
        }
        // A damaged surface resource affects material queries only. The
        // world can still use the independently decoded collision blocks.
        let surface = if entries.contains_key(&SURFACE) {
            resource(SURFACE).map(|bytes| surface::Map::Stored(bytes.into_owned()))
        } else {
            surface::Map::fallback(world_name, &table_bytes, || {
                resource(Tgi {
                    type_id: types::WORLD_TERRAIN_PAINT,
                    ..SURFACE
                })
                .map(|bytes| bytes.into_owned())
            })
        };
        Ok(Self {
            size,
            max_height: table.max_height,
            blocks,
            surface: surface.ok(),
        })
    }

    /// The world material cache is sampled at the nearest lattice point.
    pub(crate) fn surface_at(&self, xz: [f32; 2]) -> Result<u32, Unsupported> {
        self.surface
            .as_ref()
            .ok_or(Unsupported)?
            .sample(xz.map(|v| v.round_ties_even() as i64 as u32))
    }

    /// The first block of a world, without its mesh.
    #[cfg(test)]
    pub(crate) fn unreadable() -> Self {
        Self {
            size: [1; 2],
            ..Self::default()
        }
    }

    /// Height of the first intersection on a vertical ray. Keep the final
    /// subtraction unrounded for comparisons with a bridge deck.
    pub(crate) fn height(&self, x: f32, z: f32) -> Result<f64, Unsupported> {
        Ok(self
            .vertical(x, z)?
            .map_or(f64::from(super::NO_HEIGHT), |hit| {
                f64::from(self.max_height) + 10. - f64::from(hit.t)
            }))
    }

    /// The upward axis is returned when no triangle was hit.
    pub(crate) fn normal(&self, x: f32, z: f32) -> Result<Vector, Unsupported> {
        Ok(self.vertical(x, z)?.map_or([0., 1., 0.], |hit| hit.normal))
    }

    /// Ray parameter and world normal Y for a block selected in metres.
    /// Shoreline searches clip the result to their current segment.
    pub(crate) fn hit(
        &self,
        block: [i32; 2],
        origin: Vector,
        delta: Vector,
    ) -> Result<Option<(f32, f32)>, Unsupported> {
        Ok(self
            .cast(block, origin, delta)?
            .map(|hit| (hit.t, hit.normal[1])))
    }

    fn vertical(&self, x: f32, z: f32) -> Result<Option<Hit>, Unsupported> {
        let top = (f64::from(self.max_height) + 10.) as f32;
        self.cast(
            [x.floor() as i32, z.floor() as i32],
            [x, top, z],
            [0., -1., 0.],
        )
    }

    fn cast(
        &self,
        block: [i32; 2],
        origin: Vector,
        delta: Vector,
    ) -> Result<Option<Hit>, Unsupported> {
        let [x, z] = block.map(|v| (v >> 8) as usize);
        if x >= self.size[0]
            || z >= self.size[1]
            || origin.iter().chain(&delta).any(|v| !v.is_finite())
        {
            return Ok(None);
        }
        let mesh = self.blocks.get(z * self.size[0] + x).ok_or(Unsupported)?;
        let centre = [
            (x * 256 + 128) as f32,
            self.max_height as f32 * 0.5,
            (z * 256 + 128) as f32,
        ];
        Ok(mesh.cast(sub(origin, centre), delta))
    }
}

fn dot(a: Vector, b: Vector) -> f32 {
    (a[2] * b[2] + a[1] * b[1]) + a[0] * b[0]
}

fn sub(a: Vector, b: Vector) -> Vector {
    [0, 1, 2].map(|i| a[i] - b[i])
}

fn cross(a: Vector, b: Vector) -> Vector {
    [[1, 2], [2, 0], [0, 1]].map(|[i, j]| a[i] * b[j] - a[j] * b[i])
}

impl Block {
    fn new(chunk: Chunk) -> Self {
        let [lo, hi] = chunk
            .bounds
            .map(|point| [0, 1, 2].map(|i| f32::from(point[i]) * chunk.scale[i]));
        let centre = [0, 1, 2].map(|i| (lo[i] + hi[i]) * 0.5);
        let size = sub(hi, lo);
        let padding = dot(size, size).sqrt() * 0.0001;
        let radius = size.map(|extent| extent * 0.5 + (extent * 0.01).max(padding));
        let inverse = chunk.scale.map(f32::recip);
        Self {
            chunk,
            inverse,
            centre,
            radius,
        }
    }

    /// Clip the ray in metres before transforming it into vertex units.
    /// Parallel lanes only reject an origin below the lower slab.
    fn clip(&self, origin: Vector, delta: Vector) -> Option<[f32; 2]> {
        let offset = sub(origin, self.centre);
        let mut near = 1e-10_f32;
        let mut far = 1e10_f32;
        for i in 0..3 {
            if delta[i].abs() <= f32::EPSILON {
                if -offset[i] > self.radius[i] {
                    return None;
                }
                continue;
            }
            let inv = 1. / delta[i];
            let centre = -offset[i] * inv;
            let span = (self.radius[i] * inv).abs();
            if i == 0 {
                near = centre - span;
                far = centre + span;
            } else {
                near = near.max(centre - span);
                far = far.min(centre + span);
            }
        }
        (near <= far && far >= 0.).then_some([near.max(0.), far])
    }

    fn cast(&self, origin: Vector, delta: Vector) -> Option<Hit> {
        let interval = self.clip(origin, delta)?;
        let scaled = [0, 1, 2].map(|i| delta[i] * self.inverse[i]);
        let length = dot(scaled, scaled).sqrt();
        if length == 0. || !length.is_finite() {
            return None;
        }
        let direction = scaled.map(|c| c / length);
        let ray = Ray {
            origin: [0, 1, 2].map(|i| origin[i] * self.inverse[i]),
            direction,
            inverse: direction.map(|v| {
                if v.abs() > f32::EPSILON {
                    1. / v
                } else if v < 0. {
                    -1e10
                } else {
                    1e10
                }
            }),
        };
        let hit = ray.traverse(&self.chunk, 0, interval.map(|s| s * length))?;
        let normal = [0, 1, 2].map(|i| hit.normal[i] * self.inverse[i]);
        Some(Hit {
            t: hit.t / length,
            normal: crate::road_network::normalized(normal),
        })
    }
}

struct Ray {
    origin: Vector,
    direction: Vector,
    inverse: Vector,
}

impl Ray {
    /// A validated tree has at most 64 levels. Visit the nearer half first
    /// and keep both ends of the current parameter interval inclusive.
    fn traverse(&self, chunk: &Chunk, node: usize, [lo, hi]: [f32; 2]) -> Option<Hit> {
        match chunk.nodes[node] {
            Node::Split { axis, child, plane } => {
                let axis = usize::from(axis);
                let cut = (plane - self.origin[axis]) * self.inverse[axis];
                let front = usize::from(self.direction[axis] < 0.);
                let first = child as usize + front;
                let second = child as usize + 1 - front;
                if cut <= lo {
                    self.traverse(chunk, second, [lo, hi])
                } else if cut >= hi {
                    self.traverse(chunk, first, [lo, hi])
                } else {
                    self.traverse(chunk, first, [lo, cut])
                        .or_else(|| self.traverse(chunk, second, [cut, hi]))
                }
            }
            Node::Leaf { first, count } => {
                let first = first as usize;
                let mut best = None;
                let mut limit = hi;
                for face in &chunk.triangles[first..first + usize::from(count)] {
                    let vertices = face.map(|i| chunk.vertices[usize::from(i)].map(f32::from));
                    if let Some(hit) = self.intersect(vertices) {
                        if hit.t >= lo && hit.t <= limit {
                            limit = hit.t;
                            best = Some(hit);
                        }
                    }
                }
                best
            }
        }
    }

    /// Two-sided Möller–Trumbore test in quantized coordinates.
    fn intersect(&self, [a, b, c]: [Vector; 3]) -> Option<Hit> {
        let u = sub(b, a);
        let v = sub(c, a);
        let p = cross(self.direction, v);
        let determinant = dot(u, p);
        if determinant.abs() <= f32::EPSILON {
            return None;
        }
        let inverse = 1. / determinant;
        let from = sub(self.origin, a);
        let alpha = dot(from, p) * inverse;
        if !(-1e-5..=1.00001).contains(&alpha) {
            return None;
        }
        let q = cross(from, u);
        let beta = dot(self.direction, q) * inverse;
        if beta < -1e-5 || alpha + beta > 1.00001 {
            return None;
        }
        let t = dot(v, q) * inverse;
        (t >= 0.).then(|| Hit {
            t,
            normal: cross(u, v),
        })
    }
}

#[cfg(test)]
mod tests;
