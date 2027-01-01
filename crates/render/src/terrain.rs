use anyhow::{ensure, Result};
use oh_formats::rcol::{Mesh, MeshPart};
use wgpu::{Device, Queue};

use crate::{
    character_material::{ComposedTexture, Composition, Compositor, Layer, Map},
    preview::{prepare_mesh, PixelLayout, PreparedMesh, PreparedTexture},
};

/// Rectangular heightfield in metres, with X varying fastest in each Z row.
pub struct TerrainGrid<'a> {
    size: [u32; 2],
    cell_size: f32,
    heights: &'a [f32],
}

impl<'a> TerrainGrid<'a> {
    /// Borrows one height per grid corner of a plot with up to 1024 cells per side.
    pub fn new(size: [u32; 2], cell_size: f32, heights: &'a [f32]) -> Result<Self> {
        ensure!(
            size.into_iter().all(|side| (1..=1024).contains(&side)),
            "invalid terrain dimensions"
        );
        ensure!(
            cell_size.is_finite() && cell_size > 0.,
            "invalid terrain cell size"
        );
        let [width, height] = size.map(|side| side + 1);
        ensure!(
            heights.len() == (width * height) as usize,
            "incorrect terrain height count"
        );
        ensure!(
            heights.iter().all(|value| value.is_finite()),
            "non-finite terrain height"
        );
        Ok(Self {
            size,
            cell_size,
            heights,
        })
    }

    /// Builds one draw range per chunk in row-major order, with +Y-facing triangles.
    pub fn mesh(&self, chunk_cells: u32) -> Result<PreparedMesh> {
        self.mesh_with_holes(chunk_cells, &[])
    }

    /// Builds the chunked mesh without the cells marked in `holes`.
    ///
    /// `holes` has one entry per cell with X varying fastest, or is empty. Chunks
    /// keep their draw ranges when every cell in them is omitted.
    pub fn mesh_with_holes(&self, chunk_cells: u32, holes: &[bool]) -> Result<PreparedMesh> {
        ensure!(
            chunk_cells > 0,
            "terrain chunks must contain at least one cell"
        );
        ensure!(
            holes.is_empty() || holes.len() == (self.size[0] * self.size[1]) as usize,
            "incorrect terrain hole count"
        );
        let [width, depth] = self.size;
        let mut mesh = Mesh::default();
        for row in 0..=depth {
            for col in 0..=width {
                mesh.positions.push([
                    col as f32 * self.cell_size,
                    self.height(col, row),
                    row as f32 * self.cell_size,
                ]);
                mesh.normals.push(self.normal(col, row));
                mesh.uvs
                    .push([col as f32 / width as f32, row as f32 / depth as f32]);
            }
        }
        let stride = width + 1;
        for z in (0..depth).step_by(chunk_cells as usize) {
            for x in (0..width).step_by(chunk_cells as usize) {
                let end_x = x.saturating_add(chunk_cells).min(width);
                let end_z = z.saturating_add(chunk_cells).min(depth);
                let first_index = mesh.indices.len();
                for row in z..end_z {
                    for col in x..end_x {
                        if holes.get((row * width + col) as usize) == Some(&true) {
                            continue;
                        }
                        let a = row * stride + col;
                        let b = a + 1;
                        let c = a + stride;
                        mesh.indices.extend([a, c, b, b, c, c + 1]);
                    }
                }
                mesh.parts.push(MeshPart {
                    name: 0,
                    indices: first_index..mesh.indices.len(),
                    flags: 0,
                    materials: Vec::new(),
                    textures: Vec::new(),
                });
            }
        }
        prepare_mesh(&mesh)
    }

    fn height(&self, x: u32, z: u32) -> f32 {
        self.heights[(z * (self.size[0] + 1) + x) as usize]
    }

    fn normal(&self, x: u32, z: u32) -> [f32; 3] {
        let left = x.saturating_sub(1);
        let right = (x + 1).min(self.size[0]);
        let front = z.saturating_sub(1);
        let back = (z + 1).min(self.size[1]);
        // Take differences over the whole plot, including across chunk boundaries.
        let dx = (f64::from(self.height(right, z)) - f64::from(self.height(left, z)))
            / f64::from(right - left);
        let dz = (f64::from(self.height(x, back)) - f64::from(self.height(x, front)))
            / f64::from(back - front);
        glam::DVec3::new(-dx, f64::from(self.cell_size), -dz)
            .normalize()
            .as_vec3()
            .to_array()
    }
}

/// One resolved paint surface and its per-corner coverage on the heightfield.
pub struct PaintLayer<'a> {
    pub image: &'a PreparedTexture,
    pub coverage: &'a [u8],
    pub size: [u32; 2],
}

/// Terrain textures and output resolution for GPU paint composition.
pub struct Paint<'a> {
    pub output_size: [u32; 2],
    pub base: &'a PreparedTexture,
    pub layers: &'a [PaintLayer<'a>],
}

/// Composes the base and ordered sRGB overlays with interpolated linear coverage.
pub fn paint(
    device: &Device,
    queue: &Queue,
    compositor: &Compositor,
    paint: &Paint<'_>,
) -> Result<ComposedTexture> {
    let mut masks = Vec::with_capacity(paint.layers.len());
    for layer in paint.layers {
        let [width, height] = layer.size;
        ensure!(
            (2..=4097).contains(&width)
                && (2..=4097).contains(&height)
                && layer.coverage.len() == (width * height) as usize,
            "incorrect terrain coverage count"
        );
        masks.push(PreparedTexture {
            size: [width, height],
            row_pitch: width * 4,
            layout: PixelLayout::Rgba8,
            data: layer
                .coverage
                .iter()
                .flat_map(|&coverage| [coverage, 0, 0, 255])
                .collect(),
        });
    }
    let layers: Vec<_> = paint
        .layers
        .iter()
        .zip(&masks)
        .map(|(layer, mask)| Layer {
            image: Some(layer.image),
            mask: Some(mask),
            opacity: 1.,
        })
        .collect();
    compositor.compose_texture(
        device,
        queue,
        &Composition {
            size: paint.output_size,
            map: Map::Color,
            base: paint.base,
            layers: &layers,
            vertex_masks: true,
            skin: false,
            reduced: false,
        },
    )
}
