//! Ocean surface reconstructed from the installed world's sea level and ground heights.

use std::path::Path;

use anyhow::{ensure, Context, Result};
use glam::DVec2;
use oh_dbpf::{Package, Tgi};
use oh_formats::{lot, rcol::Mesh, types};
use oh_render::preview::{prepare_mesh, PreparedMesh};

const CHUNK_METRES: usize = 256;
const SHALLOW_PATCH_METRES: usize = CHUNK_METRES >> 5;
const EXTERIOR_MARGIN: f32 = 4000.0;
/// The strips outside the terrain are cut into tiles of at least this side. The
/// water fogs at its vertices, so a strip in one piece takes the fog of its far
/// corners everywhere.
const EXTERIOR_TILE_METRES: f32 = 512.0;
const EXTERIOR_GROUND_Y: f32 = -100.0;

/// The ocean in the selected lot's frame. UVs carry world XZ in metres, and normal.x
/// carries nonnegative submersion depth in metres for the dedicated sea material.
pub(in crate::lot_data) struct PreparedSea {
    pub mesh: PreparedMesh,
    pub surface_y: f32,
}

/// Loads the installed sea description and reconstructs its surface.
/// Mixed patches are clipped against the source grid at metre resolution.
pub(in crate::lot_data) fn load(
    world: &Path,
    selected_origin: [f32; 3],
    selected_heading: f32,
) -> Result<PreparedSea> {
    ensure!(
        selected_origin.iter().all(|value| value.is_finite()) && selected_heading.is_finite(),
        "invalid selected lot frame"
    );
    let package = Package::open(world).with_context(|| format!("open {}", world.display()))?;
    let sea_y = super::sea_level(&package)?;
    let bytes = super::resource(
        &package,
        Tgi {
            type_id: types::WORLD_HEIGHTMAP,
            group: 0,
            instance: 1,
        },
    )?;
    let (mut grid, size) = DepthGrid::from_heightmap(&bytes, sea_y)?;
    grid.apply_lots(&package, sea_y, size)?;
    let frame = SeaFrame::new(selected_origin, selected_heading, sea_y);
    let surface_y = frame.surface_y;
    let mut mesh = SeaMesh::new(frame);
    for z in (0..size[1]).step_by(CHUNK_METRES) {
        for x in (0..size[0]).step_by(CHUNK_METRES) {
            grid.emit(&mut mesh, [x, z], CHUNK_METRES);
        }
    }
    mesh.emit_exterior(size, sea_y - EXTERIOR_GROUND_Y);
    Ok(PreparedSea {
        mesh: mesh.finish()?,
        surface_y,
    })
}

#[derive(Clone, Copy)]
struct SeaFrame {
    origin: DVec2,
    x_axis: DVec2,
    z_axis: DVec2,
    surface_y: f32,
}

impl SeaFrame {
    fn new(origin: [f32; 3], heading: f32, sea_y: f32) -> Self {
        let (sin, cos) = f64::from(heading).sin_cos();
        Self {
            origin: DVec2::new(f64::from(origin[0]), f64::from(origin[2])),
            x_axis: DVec2::new(cos, -sin),
            z_axis: DVec2::new(sin, cos),
            surface_y: sea_y - origin[1],
        }
    }

    fn to_local(self, x: f64, z: f64) -> DVec2 {
        let offset = DVec2::new(x, z) - self.origin;
        DVec2::new(offset.dot(self.x_axis), offset.dot(self.z_axis))
    }
}

struct DepthGrid {
    stride: usize,
    values: Vec<f32>,
}

impl DepthGrid {
    fn from_heightmap(bytes: &[u8], sea_y: f32) -> Result<(Self, [usize; 2])> {
        let (header, samples) = bytes
            .split_at_checked(20)
            .context("truncated world height map")?;
        let [width, depth, scale, spacing, _] = header.as_chunks::<4>().0 else {
            anyhow::bail!("invalid world height map header");
        };
        let dimensions = [
            u32::from_le_bytes(*width) as usize,
            u32::from_le_bytes(*depth) as usize,
        ];
        let scale = f32::from_le_bytes(*scale);
        let (samples, tail) = samples.as_chunks::<2>();
        ensure!(
            dimensions
                .iter()
                .all(|&side| side > 1 && (side - 1).is_multiple_of(CHUNK_METRES))
                && dimensions[0].checked_mul(dimensions[1]) == Some(samples.len())
                && tail.is_empty()
                && f32::from_le_bytes(*spacing) == 1.0
                && scale.is_finite()
                && scale > 0.0
                && (sea_y - f32::from(u16::MAX) * scale).is_finite(),
            "unsupported world height map"
        );
        let values = samples
            .iter()
            .map(|&sample| sea_y - f32::from(u16::from_le_bytes(sample)) * scale)
            .collect();
        Ok((
            Self {
                stride: dimensions[0],
                values,
            },
            dimensions.map(|side| side - 1),
        ))
    }

    fn apply_lots(&mut self, package: &Package, sea_y: f32, extent: [usize; 2]) -> Result<()> {
        for entry in package
            .entries()
            .iter()
            .filter(|entry| entry.tgi.type_id == types::LDES)
        {
            let descriptor = super::resource(package, entry.tgi)?;
            let descriptor = lot::parse_description(&descriptor)?;
            let key = Tgi {
                type_id: types::LOT_GRID,
                group: 0x0093_d6d4,
                instance: entry.tgi.instance,
            };
            if !package.entries().iter().any(|entry| entry.tgi == key) {
                continue;
            }
            let height_data = super::resource(package, key)?;
            let heights = lot::parse_height_grid(&height_data)?;
            let ground_layer = super::ground_layer(&heights, descriptor.level_range)?;
            ensure!(
                heights.size.map(|side| side - 1) == descriptor.dimensions,
                "height grid {key} disagrees with lot dimensions"
            );

            let frame = SeaFrame::new(descriptor.origin, descriptor.heading, sea_y);
            let [width, depth] = descriptor.dimensions.map(f64::from);
            let corners = [
                frame.origin,
                frame.origin + width * frame.x_axis,
                frame.origin + depth * frame.z_axis,
                frame.origin + width * frame.x_axis + depth * frame.z_axis,
            ];
            let min = corners.into_iter().fold(frame.origin, DVec2::min).ceil();
            let max = corners.into_iter().fold(frame.origin, DVec2::max).floor();
            if max.x < 0.0 || max.y < 0.0 || min.x > extent[0] as f64 || min.y > extent[1] as f64 {
                continue;
            }
            let [min_x, min_z] = [min.x as usize, min.y as usize];
            let [max_x, max_z] = [
                (max.x as usize).min(extent[0]),
                (max.y as usize).min(extent[1]),
            ];
            for z in min_z..=max_z {
                for x in min_x..=max_x {
                    let point = frame.to_local(x as f64, z as f64);
                    if (0.0..=width).contains(&point.x) && (0.0..=depth).contains(&point.y) {
                        let ground_y =
                            sample_lot(&heights, ground_layer, point)? + descriptor.origin[1];
                        let depth = sea_y - ground_y;
                        ensure!(depth.is_finite(), "invalid sea depth at lot {}", entry.tgi);
                        self.values[z * self.stride + x] = depth;
                    }
                }
            }
        }
        Ok(())
    }

    fn sample(&self, x: usize, z: usize) -> f32 {
        self.values[z * self.stride + x]
    }

    fn emit(&self, mesh: &mut SeaMesh, [x, z]: [usize; 2], side: usize) {
        if side > 1 {
            let mut min = f32::INFINITY;
            let mut max = f32::NEG_INFINITY;
            for row in z..=z + side {
                let start = row * self.stride + x;
                for &value in &self.values[start..=start + side] {
                    min = min.min(value);
                    max = max.max(value);
                }
                if min < 0.0 && max > 0.0 {
                    break;
                }
            }
            if max <= 0.0 {
                return;
            }
            if min <= 0.0 || (side > SHALLOW_PATCH_METRES && min != max) {
                let half = side / 2;
                for origin in [[x, z], [x + half, z], [x, z + half], [x + half, z + half]] {
                    self.emit(mesh, origin, half);
                }
                return;
            }
        }

        let corners = [[x, z], [x + side, z], [x, z + side], [x + side, z + side]];
        mesh.emit_patch(corners.map(|[x, z]| ([x as f32, z as f32], self.sample(x, z))));
    }
}

fn sample_lot(grid: &lot::HeightGrid<'_>, layer: u32, point: DVec2) -> Result<f32> {
    let [x, z] = grid.size.map(|side| side - 2);
    let base_x = (point.x as u32).min(x);
    let base_z = (point.y as u32).min(z);
    let dx = (point.x - f64::from(base_x)) as f32;
    let dz = (point.y - f64::from(base_z)) as f32;
    let height = |x, z| {
        grid.sample(layer, base_x + x, base_z + z)
            .context("missing lot ground sample")
    };
    // The lot terrain triangles meet between (1, 0) and (0, 1).
    let b = height(1, 0)?;
    let c = height(0, 1)?;
    Ok(if dx + dz <= 1.0 {
        let a = height(0, 0)?;
        a + dx * (b - a) + dz * (c - a)
    } else {
        let d = height(1, 1)?;
        d + (1.0 - dz) * (b - d) + (1.0 - dx) * (c - d)
    })
}

type Corner = ([f32; 2], f32);

struct SeaMesh {
    frame: SeaFrame,
    mesh: Mesh,
}

impl SeaMesh {
    fn new(frame: SeaFrame) -> Self {
        Self {
            frame,
            mesh: Mesh::default(),
        }
    }

    fn emit_patch(&mut self, [a, b, c, d]: [Corner; 4]) {
        self.emit_triangle([a, c, d]);
        self.emit_triangle([a, d, b]);
    }

    fn emit_exterior(&mut self, extent: [usize; 2], depth: f32) {
        let [width, height] = extent.map(|extent| extent as f32);
        let margin = EXTERIOR_MARGIN;
        for [x0, z0, x1, z1] in [
            [-margin, -margin, width + margin, 0.0],
            [-margin, height, width + margin, height + margin],
            [-margin, 0.0, 0.0, height],
            [width, 0.0, width + margin, height],
        ] {
            let tiles =
                [x1 - x0, z1 - z0].map(|side| (side / EXTERIOR_TILE_METRES).max(1.0) as usize);
            let at = |x: usize, z: usize| {
                [
                    x0 + (x1 - x0) * (x as f32 / tiles[0] as f32),
                    z0 + (z1 - z0) * (z as f32 / tiles[1] as f32),
                ]
            };
            for z in 0..tiles[1] {
                for x in 0..tiles[0] {
                    let corners = [at(x, z), at(x + 1, z), at(x, z + 1), at(x + 1, z + 1)];
                    self.emit_patch(corners.map(|xz| (xz, depth)));
                }
            }
        }
    }

    fn emit_triangle(&mut self, points: [Corner; 3]) {
        if points.iter().all(|&(_, depth)| depth <= 0.0) {
            return;
        }
        let mut polygon = [([0.0; 2], 0.0); 4];
        let mut count = 0;
        for (i, (a, da)) in points.into_iter().enumerate() {
            let (b, db) = points[(i + 1) % 3];
            if da >= 0.0 {
                polygon[count] = (a, da);
                count += 1;
            }
            if (da > 0.0 && db < 0.0) || (da < 0.0 && db > 0.0) {
                let t = da / (da - db);
                polygon[count] = (
                    std::array::from_fn(|axis| a[axis] + t * (b[axis] - a[axis])),
                    0.0,
                );
                count += 1;
            }
        }

        let base = self.mesh.positions.len() as u32;
        for &([x, z], depth) in &polygon[..count] {
            let local = self.frame.to_local(f64::from(x), f64::from(z));
            self.mesh
                .positions
                .push([local.x as f32, self.frame.surface_y, local.y as f32]);
            self.mesh.normals.push([depth, 0.0, 0.0]);
            self.mesh.uvs.push([x, z]);
        }
        for next in 1..count as u32 - 1 {
            self.mesh
                .indices
                .extend([base, base + next, base + next + 1]);
        }
    }

    fn finish(self) -> Result<PreparedMesh> {
        prepare_mesh(&self.mesh)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lot_height_uses_the_rendered_saddle_diagonal() {
        let mut bytes: Vec<_> = [1u32, 2, 2, 1]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        bytes.extend(
            [0.0f32, 6.0, 2.0, 0.0]
                .into_iter()
                .flat_map(f32::to_le_bytes),
        );
        let grid = lot::parse_height_grid(&bytes).unwrap();
        for (x, z, expected) in [(0.75, 0.125, 2.25), (0.5, 0.5, 4.0), (0.875, 0.25, 2.25)] {
            assert_eq!(sample_lot(&grid, 0, DVec2::new(x, z)).unwrap(), expected);
        }
        bytes[12..16].copy_from_slice(&2u32.to_le_bytes());
        bytes.splice(16..16, (-3_f32).to_le_bytes().repeat(4));
        let grid = lot::parse_height_grid(&bytes).unwrap();
        let layer = super::super::ground_layer(&grid, [-1, 0]).unwrap();
        assert_eq!(sample_lot(&grid, layer, DVec2::splat(0.5)).unwrap(), 4.);
    }

    #[test]
    fn shoreline_is_clipped_and_preserves_world_coordinates_and_depth() {
        let depths = [0.25, -0.75, 0.25, -0.75];
        let grid = DepthGrid {
            stride: 2,
            values: depths.to_vec(),
        };
        let frame = SeaFrame::new([0.0, 10.0, 0.0], std::f32::consts::FRAC_PI_2, 12.0);
        let mut mesh = SeaMesh::new(frame);
        grid.emit(&mut mesh, [0, 0], 1);
        let mesh = mesh.finish().unwrap();
        assert!(!mesh.triangles.is_empty());
        assert!(mesh.vertices.iter().all(|v| {
            v.uv[0] <= 0.25
                && v.position[1] == 2.0
                && v.normal[0] >= 0.0
                && (v.position[2] - v.uv[0]).abs() < 1e-6
        }));
        assert!(mesh
            .vertices
            .iter()
            .any(|v| v.uv[0] == 0.25 && v.normal[0] == 0.0));
        assert!(mesh
            .vertices
            .iter()
            .any(|v| v.uv[0] == 0.0 && v.normal[0] == 0.25));
    }

    #[test]
    fn submerged_sample_between_dry_corners_is_retained() {
        let grid = DepthGrid {
            stride: 3,
            values: vec![-1.0, -1.0, -1.0, -1.0, 1.0, -1.0, -1.0, -1.0, -1.0],
        };
        let mut mesh = SeaMesh::new(SeaFrame::new([0.0; 3], 0.0, 5.0));
        grid.emit(&mut mesh, [0, 0], 2);
        let mesh = mesh.finish().unwrap();
        assert!(mesh
            .vertices
            .iter()
            .any(|v| v.uv == [1.0, 1.0] && v.normal[0] == 1.0));
        assert!(mesh
            .vertices
            .iter()
            .all(|v| { (0.5..=1.5).contains(&v.uv[0]) && (0.5..=1.5).contains(&v.uv[1]) }));
    }

    /// The fog reaches the sea at its vertices: between them it must stay close to
    /// the fog of the place itself, or the sea ends in a line at the terrain's edge.
    #[test]
    fn the_sea_outside_the_terrain_fades_with_the_distance() {
        let mut mesh = SeaMesh::new(SeaFrame::new([0.0; 3], 0.0, 0.0));
        mesh.emit_exterior([2048, 2048], 100.0);
        let mesh = mesh.finish().unwrap();
        // High above the middle of the town, with the fog of the distant zoom.
        let eye = [1024.0, 400.0, 1024.0_f32];
        let fog = |[x, y, z]: [f32; 3]| {
            let far = glam::Vec3::new(x, y, z).distance(eye.into());
            ((far - 10.0) / 2990.0).clamp(0.0, 1.0).powi(3)
        };
        let mut area = 0.0;
        for triangle in mesh.triangles.as_chunks::<3>().0 {
            let [a, b, c] = triangle.map(|i| mesh.vertices[i as usize].position);
            let middle = std::array::from_fn(|axis| (a[axis] + b[axis] + c[axis]) / 3.0);
            let seen = [a, b, c].map(fog).iter().sum::<f32>() / 3.0;
            assert!((seen - fog(middle)).abs() < 0.25, "{middle:?}: fog {seen}");
            area += ((b[0] - a[0]) * (c[2] - a[2]) - (c[0] - a[0]) * (b[2] - a[2])).abs() / 2.0;
        }
        // The strips still cover 4000 m around the terrain, without the terrain.
        let expected = 10048.0_f32.powi(2) - 2048.0_f32.powi(2);
        assert!((area - expected).abs() < expected * 1e-4, "{area}");
    }

    /// Prints how much of a world the sea covers.
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR with the installed worlds"]
    fn every_installed_world_gives_its_sea() -> Result<()> {
        let mut count = 0;
        for path in super::super::installed_worlds()?.2 {
            let start = std::time::Instant::now();
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            let sea = load(&path, [0.; 3], 0.).with_context(|| name.clone())?;
            assert!(sea.surface_y.is_finite(), "{name}");
            let vertices = &sea.mesh.vertices;
            let inside = vertices
                .iter()
                .filter(|v| v.uv.iter().all(|&at| at > 0. && at < 2048.));
            eprintln!(
                "{name}: sea {} m, {} vertices, {} inside, {:.1?}",
                sea.surface_y,
                vertices.len(),
                inside.count(),
                start.elapsed()
            );
            count += 1;
        }
        assert!(count > 1);
        Ok(())
    }
}
