use std::ops::Range;

use anyhow::{ensure, Context, Result};
use oh_formats::{rcol::Mesh, texture};

mod gpu;
mod shadows;
mod view;

pub use gpu::{
    BurntFloor, BurntMaterial, BurntVertex, FullBrightPart, GpuCube, GpuFarTerrainAtlas, GpuImage,
    GpuMaterials, GpuMesh, HeadDraw, HeadLights, HeadPipeline, IndicatorDraw, Influence,
    InstanceBatch, InstanceBuffer, InteriorLightmapPart, MirrorMode, OrbitCamera, PartLighting,
    ParticleModel, ParticleModelDraw, ParticlePass, ParticleSprite, ParticleVelocityBasis,
    PendingSceneTiming, PickSample, PickedGeometry, PortraitProgram, PortraitSurface,
    PreparedTerrainShadow, PreviewRenderer, RenderTarget, SceneBatches, SceneEffects,
    SceneInstances, SceneLight, ScenePicker, SceneProbe, SceneRenderer, SceneSurface, SceneTimes,
    SeaMaterialSource, SeaProfile, Skinning, SkinningPipeline, StaticBatch, TerrainPaintLayer,
    TerrainShadowFrame, WorldFarTerrainSource, WorldTerrainChunk, WorldTerrainLightMaps,
    WorldTerrainNormalMaps, WorldTerrainPaint,
};
pub use shadows::{camera_cascades, Cascade, CascadeSettings, TerrainShadowCamera};
pub use view::{CameraView, GammaCurve, Instance, SkyGradient, TerrainFog, ViewFrustum};
pub use wgpu;

/// Interleaved position, surface normal and UV.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
}

/// Validated vertex and index data ready for upload.
#[derive(Debug)]
pub struct PreparedMesh {
    pub vertices: Vec<Vertex>,
    pub triangles: Vec<u32>,
    pub lines: Vec<u32>,
    pub parts: Vec<Range<u32>>,
    /// Ordinals drawn after the opaque scene with the DropShadow blend state.
    drop_shadows: Vec<usize>,
    /// Refractive actor indicator parts and their material parameters.
    pub indicators: Vec<(usize, oh_formats::rcol::IndicatorMaterial)>,
    pub center: [f32; 3],
    pub radius: f32,
}

impl PreparedMesh {
    /// Offsets positions and the culling center without modifying normals or bounds.
    pub fn translate(&mut self, offset: [f32; 3]) {
        for vertex in &mut self.vertices {
            for (position, offset) in vertex.position.iter_mut().zip(offset) {
                *position += offset;
            }
        }
        for (center, offset) in self.center.iter_mut().zip(offset) {
            *center += offset;
        }
    }

    /// Returns the bytes occupied by its vertex, triangle and line arrays.
    pub fn buffer_bytes(&self) -> usize {
        std::mem::size_of_val(self.vertices.as_slice())
            + std::mem::size_of_val(self.triangles.as_slice())
            + std::mem::size_of_val(self.lines.as_slice())
    }
}

/// Interleaves vertex attributes, validates draw ranges and generates line indices.
pub fn prepare_mesh(mesh: &Mesh) -> Result<PreparedMesh> {
    let vertex_count = mesh.positions.len();
    ensure!(
        vertex_count > 0 && mesh.normals.len() == vertex_count && mesh.uvs.len() == vertex_count,
        "inconsistent vertex arrays"
    );
    ensure!(
        !mesh.indices.is_empty()
            && mesh.indices.len().is_multiple_of(3)
            && mesh.indices.len() <= u32::MAX as usize / 2
            && mesh
                .indices
                .iter()
                .all(|&index| (index as usize) < vertex_count),
        "invalid triangle indices"
    );
    let mut min = mesh.positions[0];
    let mut max = min;
    for &index in &mesh.indices {
        let position = mesh.positions[index as usize];
        ensure!(
            position.iter().all(|value| value.is_finite()),
            "non-finite mesh position"
        );
        for axis in 0..3 {
            min[axis] = min[axis].min(position[axis]);
            max[axis] = max[axis].max(position[axis]);
        }
    }
    let center = std::array::from_fn(|axis| 0.5 * min[axis] + 0.5 * max[axis]);
    let half = std::array::from_fn::<_, 3, _>(|axis| max[axis] - center[axis]);
    let radius = half[0].hypot(half[1]).hypot(half[2]).max(0.001);
    ensure!(radius.is_finite(), "mesh bounds overflow");
    let mut vertices: Vec<_> = mesh
        .positions
        .iter()
        .zip(&mesh.normals)
        .zip(&mesh.uvs)
        .map(|((&position, &normal), &uv)| Vertex {
            position,
            normal,
            uv,
        })
        .collect();
    let lines = mesh
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .flat_map(|face| [face[0], face[1], face[1], face[2], face[2], face[0]])
        .collect();
    let mut parts = Vec::with_capacity(mesh.parts.len().max(1));
    let mut drop_shadows = Vec::new();
    for (index, part) in mesh.parts.iter().enumerate() {
        let range = &part.indices;
        ensure!(
            range.start <= range.end
                && range.end <= mesh.indices.len()
                && range.start.is_multiple_of(3)
                && range.end.is_multiple_of(3),
            "invalid mesh part range"
        );
        if mesh.part_shader(index) == Some(oh_formats::rcol::DROP_SHADOW_SHADER) {
            drop_shadows.push(index);
            // This vertex declaration has no normal. Reuse its input slot
            // for the extra atlas coordinate without growing every vertex.
            for &vertex in &mesh.indices[range.clone()] {
                let vertex = vertex as usize;
                vertices[vertex].normal = [
                    mesh.drop_shadow_offsets.get(vertex).copied().unwrap_or(0.),
                    0.,
                    0.,
                ];
            }
        }
        parts.push(range.start as u32..range.end as u32);
    }
    if parts.is_empty() {
        parts.push(0..mesh.indices.len() as u32);
    }
    Ok(PreparedMesh {
        vertices,
        triangles: mesh.indices.clone(),
        lines,
        parts,
        drop_shadows,
        indicators: mesh.indicators.clone(),
        center,
        radius,
    })
}

/// Pixel or block format used for the preview's base texture level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelLayout {
    Bc1,
    Bc3,
    Rgba8,
}

/// Tightly packed color data or native BC blocks.
#[derive(Debug)]
pub struct PreparedTexture {
    pub size: [u32; 2],
    pub row_pitch: u32,
    pub layout: PixelLayout,
    pub data: Vec<u8>,
}

impl PreparedTexture {
    /// Bytes resident on the GPU after an sRGB color upload, generated levels included.
    pub fn srgb_upload_bytes(&self) -> u64 {
        let mut bytes = self.data.len() as u64;
        if self.layout == PixelLayout::Rgba8 && !self.size.contains(&0) {
            let mut size = self.size;
            while size != [1, 1] {
                size = [(size[0] / 2).max(1), (size[1] / 2).max(1)];
                bytes += u64::from(size[0]) * u64::from(size[1]) * 4;
            }
        }
        bytes
    }

    /// Returns the smaller levels of a tightly packed sRGB RGBA8 image, largest first.
    ///
    /// Each level halves both sides (never below one texel) and averages up to 2x2
    /// parents in linear light, so minified finishes keep their mean brightness.
    /// Other layouts have no generated levels.
    pub fn srgb_mip_chain(&self) -> Vec<([u32; 2], Vec<u8>)> {
        if self.layout != PixelLayout::Rgba8 || self.size.contains(&0) {
            return Vec::new();
        }
        let [width, height] = self.size;
        let mut linear = Vec::with_capacity((width * height * 4) as usize);
        for row in 0..height {
            let start = (row * self.row_pitch) as usize;
            for texel in self.data[start..start + (width * 4) as usize]
                .as_chunks::<4>()
                .0
            {
                linear.extend(texel[..3].iter().map(|&c| srgb_to_linear(c)));
                linear.push(f32::from(texel[3]) / 255.);
            }
        }
        let mut size = self.size;
        let mut levels = Vec::new();
        while size != [1, 1] {
            let next = [(size[0] / 2).max(1), (size[1] / 2).max(1)];
            let mut reduced = Vec::with_capacity((next[0] * next[1] * 4) as usize);
            for y in 0..next[1] {
                for x in 0..next[0] {
                    let mut sum = [0_f32; 4];
                    let xs = [2 * x, (2 * x + 1).min(size[0] - 1)];
                    let ys = [2 * y, (2 * y + 1).min(size[1] - 1)];
                    for sy in ys {
                        for sx in xs {
                            let at = ((sy * size[0] + sx) * 4) as usize;
                            for (total, value) in sum.iter_mut().zip(&linear[at..at + 4]) {
                                *total += value;
                            }
                        }
                    }
                    reduced.extend(sum.map(|total| total / 4.));
                }
            }
            let bytes = reduced
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|texel| {
                    [
                        linear_to_srgb(texel[0]),
                        linear_to_srgb(texel[1]),
                        linear_to_srgb(texel[2]),
                        (texel[3] * 255.).round() as u8,
                    ]
                })
                .collect();
            levels.push((next, bytes));
            linear = reduced;
            size = next;
        }
        levels
    }
}

fn srgb_to_linear(value: u8) -> f32 {
    let c = f32::from(value) / 255.;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(value: f32) -> u8 {
    let c = value.clamp(0., 1.);
    let s = if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1. / 2.4) - 0.055
    };
    (s * 255.).round() as u8
}

/// A square reflection probe with six authored, largest-first RGBA8 mip chains.
#[derive(Debug)]
pub struct PreparedCube {
    /// Face order is +X, -X, +Y, -Y, +Z, -Z, as in a complete DDS cubemap.
    pub faces: [Vec<PreparedTexture>; 6],
}

/// Preserves the original BC1/BC3 payload when supported by the adapter.
pub fn prepare_texture(bytes: &[u8], compressed: bool) -> Result<PreparedTexture> {
    let texture = texture::parse(bytes)?;
    let mip = texture
        .mips()
        .first()
        .context("texture has no base level")?;
    let (width, height) = mip.dimensions();
    if compressed && width.is_multiple_of(4) && height.is_multiple_of(4) {
        let layout = match texture.format() {
            texture::Format::Bc1 => Some(PixelLayout::Bc1),
            texture::Format::Bc3 => Some(PixelLayout::Bc3),
            _ => None,
        };
        if let Some(layout) = layout {
            return Ok(PreparedTexture {
                size: [width, height],
                row_pitch: mip.row_pitch().try_into()?,
                layout,
                data: mip.data().to_vec(),
            });
        }
    }
    Ok(PreparedTexture {
        size: [width, height],
        row_pitch: width.checked_mul(4).context("texture pitch overflow")?,
        layout: PixelLayout::Rgba8,
        data: texture.to_rgba8(0)?,
    })
}
