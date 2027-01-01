use std::ops::Range;

use anyhow::{ensure, Context, Result};
use oh_formats::{
    rcol::{Mesh, SHADERS_WITHOUT_LAMPS},
    texture,
};

mod gpu;
mod shadows;
mod view;

pub use gpu::{
    mirror_view, supported_samples, BakedLightPart, BurntFloor, BurntMaterial, BurntVertex,
    CaptureLight, EmissionPart, FullBrightPart, GhostFrame, GhostMaterial, GhostSurface,
    GlassSight, GpuCube, GpuFarTerrainAtlas, GpuImage, GpuMaterials, GpuMesh, HeadDraw, HeadLights,
    HeadPipeline, IndicatorDraw, Influence, InstanceBatch, InstanceBuffer, InteriorLightmapPart,
    LampMap, LampTile, LampTiles, LightmapUse, MirrorGlass, MirrorMode, ObjectLamp, OccultSurface,
    OrbitCamera, PartLighting, ParticleAlign, ParticleBlend, ParticleFluid, ParticleModel,
    ParticleModelDraw, ParticlePass, ParticleSprite, ParticleVelocityBasis, PendingSceneTiming,
    PickSample, PickedGeometry, PlantDraw, PlantInstances, PlantMesh, PlantPart, PlantVertex,
    PoolMaterial, PoolMaterialSource, PortraitProgram, PortraitSurface, PrecipitationDraw,
    PreparedTerrainShadow, PreviewRenderer, ReflectedParticles, RenderTarget, SceneBatches,
    SceneEffects, SceneInstances, SceneLight, SceneMirror, ScenePicker, SceneProbe, SceneRenderer,
    SceneSurface, SceneTimes, SeaMaterialSource, SeaProfile, Skinning, SkinningPipeline,
    SkyMaterialSource, StaticBatch, TerrainPaintGpu, TerrainPaintLayer, TerrainShadowFrame,
    WorldFarTerrainSource, WorldTerrainChunk, WorldTerrainLightMaps, WorldTerrainNormalMaps,
    WorldTerrainPaint, MAX_OBJECT_LAMPS, SHADOWLESS, SOLID,
};
pub use shadows::{camera_cascades, Cascade, CascadeSettings, TerrainShadowCamera};
pub use view::{
    CameraView, GammaCurve, Instance, SkyBodies, SkyClouds, SkyGradient, TerrainFog, ViewFrustum,
    WaterLight,
};
pub use wgpu;

/// Interleaved position, surface normal and UV.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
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
    /// Parts that lie in the plane of the floor and cover it.
    rugs: Vec<usize>,
    /// Linear colours of parts for the case that they have no image.
    plain_colors: Vec<(usize, [f32; 3])>,
    /// Refractive actor indicator parts and their material parameters.
    pub indicators: Vec<(usize, oh_formats::rcol::IndicatorMaterial)>,
    pub center: [f32; 3],
    pub radius: f32,
    /// Whether the shader of any part takes the light of lamps outdoors.
    pub takes_lamps: bool,
}

impl PreparedMesh {
    /// Whether the material of a part names a colour in place of an image.
    pub fn has_plain_color(&self, part: usize) -> bool {
        self.plain_colors.iter().any(|&(plain, _)| plain == part)
    }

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

    /// Adds triangles that no part draws until [`GpuMesh::set_part_draw`]
    /// selects the returned range.
    pub fn append_triangles(&mut self, indices: &[u32]) -> Result<Range<u32>> {
        let (faces, rest) = indices.as_chunks::<3>();
        let end = self.triangles.len() + indices.len();
        ensure!(
            rest.is_empty()
                && end <= u32::MAX as usize / 2
                && indices.iter().all(|&i| (i as usize) < self.vertices.len()),
            "invalid alternative triangles"
        );
        let range = self.triangles.len() as u32..end as u32;
        self.triangles.extend_from_slice(indices);
        self.lines.extend(face_lines(faces));
        Ok(range)
    }

    /// Returns the bytes occupied by its vertex, triangle and line arrays.
    pub fn buffer_bytes(&self) -> usize {
        std::mem::size_of_val(self.vertices.as_slice())
            + std::mem::size_of_val(self.triangles.as_slice())
            + std::mem::size_of_val(self.lines.as_slice())
    }
}

fn face_lines(faces: &[[u32; 3]]) -> impl Iterator<Item = u32> + '_ {
    faces.iter().flat_map(|&[a, b, c]| [a, b, b, c, c, a])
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
    let lines = face_lines(mesh.indices.as_chunks::<3>().0).collect();
    let mut parts = Vec::with_capacity(mesh.parts.len().max(1));
    let mut drop_shadows = Vec::new();
    let mut rugs = Vec::new();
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
        if mesh.part_shader(index) == Some(oh_formats::rcol::RUG_SHADER) {
            rugs.push(index);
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
        rugs,
        plain_colors: mesh.plain_colors.clone(),
        indicators: mesh.indicators.clone(),
        center,
        radius,
        takes_lamps: mesh.parts.is_empty()
            || (0..mesh.parts.len()).any(|part| {
                (mesh.part_shader(part))
                    .is_none_or(|shader| !SHADERS_WITHOUT_LAMPS.contains(&shader))
            }),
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
#[derive(Clone, Debug)]
pub struct PreparedTexture {
    pub size: [u32; 2],
    pub row_pitch: u32,
    pub layout: PixelLayout,
    pub data: Vec<u8>,
}

/// The smaller levels of an image, largest first: size and packed data in the
/// layout of the image.
pub type MipLevels = Vec<([u32; 2], Vec<u8>)>;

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
    pub fn srgb_mip_chain(&self) -> MipLevels {
        if self.layout != PixelLayout::Rgba8 || self.size.contains(&0) {
            return Vec::new();
        }
        // An object texture has up to a million samples to convert.
        let decode: [f32; 256] = std::array::from_fn(|value| srgb_to_linear(value as u8));
        let encode = SrgbEncoder::shared();
        let mut size = self.size.map(|side| side as usize);
        let mut linear = Vec::with_capacity(size[0] * size[1]);
        for row in self.data.chunks(self.row_pitch as usize).take(size[1]) {
            let texels = row[..size[0] * 4].as_chunks::<4>().0;
            linear.extend(texels.iter().map(|&[r, g, b, a]| {
                let [r, g, b] = [r, g, b].map(|c| decode[usize::from(c)]);
                [r, g, b, f32::from(a) / 255.]
            }));
        }
        let mut levels = Vec::new();
        while size != [1, 1] {
            let next = size.map(|side| (side / 2).max(1));
            let mut reduced = Vec::with_capacity(next[0] * next[1]);
            for y in 0..next[1] {
                let [upper, lower] = [2 * y, (2 * y + 1).min(size[1] - 1)]
                    .map(|row| &linear[row * size[0]..][..size[0]]);
                for x in 0..next[0] {
                    let (left, right) = (2 * x, (2 * x + 1).min(size[0] - 1));
                    let parents = [upper[left], upper[right], lower[left], lower[right]];
                    let mut sum = [0_f32; 4];
                    for parent in parents {
                        for (total, value) in sum.iter_mut().zip(parent) {
                            *total += value;
                        }
                    }
                    reduced.push(sum.map(|total| total / 4.));
                }
            }
            let bytes = reduced
                .iter()
                .flat_map(|&[r, g, b, a]: &[f32; 4]| {
                    let [r, g, b] = [r, g, b].map(|c| encode.get(c));
                    [r, g, b, (a * 255.).round() as u8]
                })
                .collect();
            levels.push((next.map(|side| side as u32), bytes));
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

/// [`linear_to_srgb`] for whole images. A step of the table holds the byte
/// that both its ends encode to, or nothing where the byte changes inside.
struct SrgbEncoder([Option<u8>; Self::STEPS]);

impl SrgbEncoder {
    const STEPS: usize = 4096;

    fn shared() -> &'static Self {
        static TABLE: std::sync::LazyLock<SrgbEncoder> = std::sync::LazyLock::new(|| {
            SrgbEncoder(std::array::from_fn(|step| {
                let end = |step: usize| step as f32 / SrgbEncoder::STEPS as f32;
                let byte = linear_to_srgb(end(step));
                (byte == linear_to_srgb(end(step + 1))).then_some(byte)
            }))
        });
        &TABLE
    }

    fn get(&self, value: f32) -> u8 {
        let step = (value * Self::STEPS as f32) as usize;
        match self.0.get(step) {
            Some(&Some(byte)) => byte,
            _ => linear_to_srgb(value),
        }
    }
}

/// A square reflection probe with six authored, largest-first RGBA8 mip chains.
#[derive(Clone, Debug)]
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

/// [`prepare_texture`] with the smaller levels: those of the file for BC data,
/// otherwise [`PreparedTexture::srgb_mip_chain`].
pub fn prepare_texture_levels(
    bytes: &[u8],
    compressed: bool,
) -> Result<(PreparedTexture, MipLevels)> {
    let base = prepare_texture(bytes, compressed)?;
    if base.layout == PixelLayout::Rgba8 {
        let levels = base.srgb_mip_chain();
        return Ok((base, levels));
    }
    let texture = texture::parse(bytes)?;
    let mut size = base.size;
    let mut levels = MipLevels::new();
    for mip in texture.mips().iter().skip(1) {
        size = size.map(|side| side / 2);
        let (width, height) = mip.dimensions();
        // The GPU takes only whole blocks here.
        if [width, height] != size || size.iter().any(|side| *side == 0 || side % 4 != 0) {
            break;
        }
        levels.push((size, mip.data().to_vec()));
    }
    Ok((base, levels))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fence_takes_no_lamps_outdoors() -> Result<()> {
        const PHONG: u32 = 0xB910_5A6D;
        const FENCE: u32 = 0x6710_7FE8;
        let takes = |shaders: &[Option<u32>]| {
            let part = |_: &_| oh_formats::rcol::MeshPart {
                name: 0,
                flags: 0,
                indices: 0..3,
                materials: Vec::new(),
                textures: Vec::new(),
            };
            let mesh = Mesh {
                positions: vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
                normals: vec![[0., 0., 1.]; 3],
                uvs: vec![[0.; 2]; 3],
                indices: vec![0, 1, 2],
                parts: shaders.iter().map(part).collect(),
                part_shaders: shaders.to_vec(),
                ..Default::default()
            };
            prepare_mesh(&mesh).map(|mesh| mesh.takes_lamps)
        };
        assert!(!takes(&[Some(FENCE)])?);
        assert!(takes(&[Some(PHONG)])?);
        assert!(takes(&[Some(FENCE), Some(PHONG)])?);
        assert!(takes(&[None])?);
        Ok(())
    }

    /// The chain spelled out texel by texel.
    fn plain_mip_chain(texture: &PreparedTexture) -> Vec<([u32; 2], Vec<u8>)> {
        let [width, height] = texture.size;
        let mut linear = Vec::with_capacity((width * height * 4) as usize);
        for row in 0..height {
            let start = (row * texture.row_pitch) as usize;
            for texel in texture.data[start..start + (width * 4) as usize]
                .as_chunks::<4>()
                .0
            {
                linear.extend(texel[..3].iter().map(|&c| srgb_to_linear(c)));
                linear.push(f32::from(texel[3]) / 255.);
            }
        }
        let mut size = texture.size;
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

    #[test]
    fn mip_chains_are_the_bytes_of_the_plain_reduction() {
        for (size, padding) in [([64, 32], 0), ([7, 13], 12), ([1, 9], 0), ([5, 1], 4)] {
            let row_pitch = size[0] * 4 + padding;
            let texture = PreparedTexture {
                size,
                row_pitch,
                layout: PixelLayout::Rgba8,
                data: (0..row_pitch * size[1])
                    .map(|at| (at.wrapping_mul(2_654_435_761) >> 24) as u8)
                    .collect(),
            };
            let chain = texture.srgb_mip_chain();
            assert!(!chain.is_empty());
            assert_eq!(chain, plain_mip_chain(&texture), "{size:?}");
        }
    }

    fn encodes_like_the_formula(values: impl Iterator<Item = u32>) {
        let encoder = SrgbEncoder::shared();
        for bits in values {
            let value = f32::from_bits(bits);
            assert_eq!(encoder.get(value), linear_to_srgb(value), "{value:e}");
        }
    }

    #[test]
    fn the_srgb_table_changes_no_byte() {
        encodes_like_the_formula((0..=1.1_f32.to_bits()).step_by(997));
        for value in [-1., f32::NAN, f32::INFINITY, 1.] {
            encodes_like_the_formula(std::iter::once(f32::to_bits(value)));
        }
    }

    #[test]
    #[ignore = "goes through every value from 0 to 1"]
    fn the_srgb_table_changes_no_byte_of_any_value() {
        encodes_like_the_formula(0..=1_f32.to_bits());
    }
}
