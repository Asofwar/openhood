//! Grown plants: branches, fronds and leaves with their own vertex layout.
use std::ops::Range;

use anyhow::{ensure, Result};
use glam::Vec3;
use wgpu::{util::DeviceExt, *};

use super::super::samples::SampledDevice;
use super::resources::{scene_pipeline, set_opacity, Mixing, DEPTH_ONLY, FADED};
use crate::preview::gpu::{vertex_layouts, GpuImage, Instance, InstanceBuffer};

/// Corner of a plant triangle.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct PlantVertex {
    /// Position in metres. For a leaf card the point where the leaf hangs.
    pub position: [f32; 3],
    /// Offset in metres to the right and up as the camera sees it.
    pub corner: [f32; 2],
    /// Direction of the surface for the light.
    pub normal: [f32; 3],
    /// Place on the texture.
    pub uv: [f32; 2],
    /// Multiplier for the stored texture color.
    pub color: [f32; 3],
}

/// Uploaded triangles of one kind of plant with all its levels of detail.
pub struct PlantMesh {
    vertices: Buffer,
    indices: Buffer,
    index_count: u32,
    /// Bark and atlas. A part without its texture is not drawn.
    textures: [Option<GpuImage>; 2],
}

impl PlantMesh {
    /// Uploads the triangles. `bark` covers the branches, `atlas` the rest.
    ///
    /// # Errors
    ///
    /// Returns an error for an index without a vertex and for more data than one
    /// GPU buffer holds.
    pub fn new(
        device: &Device,
        vertices: &[PlantVertex],
        indices: &[u32],
        [bark, atlas]: [Option<GpuImage>; 2],
    ) -> Result<Self> {
        ensure!(
            indices
                .iter()
                .all(|&index| (index as usize) < vertices.len()),
            "plant index without a vertex"
        );
        let buffer = |label, contents: &[u8], usage| -> Result<Buffer> {
            ensure!(
                contents.len() as u64 <= device.limits().max_buffer_size,
                "plant exceeds the GPU buffer limit"
            );
            Ok(device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some(label),
                contents,
                usage,
            }))
        };
        Ok(Self {
            vertices: buffer(
                "Plant vertices",
                bytemuck::cast_slice(vertices),
                BufferUsages::VERTEX,
            )?,
            indices: buffer(
                "Plant triangles",
                bytemuck::cast_slice(indices),
                BufferUsages::INDEX,
            )?,
            index_count: indices.len().try_into()?,
            textures: [bark, atlas],
        })
    }

    /// Bytes of the triangles in GPU memory.
    pub fn bytes(&self) -> u64 {
        self.vertices.size() + self.indices.size()
    }
}

/// Triangles that share a texture and their instances.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlantPart {
    /// Range of the plant's indices.
    pub indices: Range<u32>,
    /// Whether the part uses the bark texture instead of the atlas.
    pub bark: bool,
    /// Range of [`PlantInstances::transforms`].
    pub instances: Range<u32>,
}

/// Plants of one kind. Those with an opacity below one are one plant only.
pub struct PlantDraw<'a> {
    pub mesh: &'a PlantMesh,
    pub parts: &'a [PlantPart],
    /// One for a solid plant. At zero it only casts a shadow.
    pub opacity: f32,
    /// Not in the view, not even with its shadow. It only keeps the rain out.
    pub out_of_view: bool,
}

/// What a pass draws the plants for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::preview::gpu) enum PlantPass {
    Color,
    Shadow,
    RainCover,
}

/// All grown plants of a frame.
///
/// The depth threshold of [`Instance::with_billboard_frames`] is the texture alpha
/// below which a texel is cut away. Raising it to one dissolves a level of detail.
pub struct PlantInstances<'a> {
    /// Transforms with billboard attributes.
    pub buffer: &'a InstanceBuffer,
    pub transforms: &'a [Instance],
    pub draws: &'a [PlantDraw<'a>],
}

impl<'a> PlantInstances<'a> {
    pub(super) fn write(&self, queue: &Queue) -> Result<()> {
        ensure!(
            self.buffer.supports_billboards(),
            "plant instances need billboard attributes"
        );
        for draw in self.draws {
            ensure!(
                draw.parts.iter().all(|part| {
                    part.indices.end <= draw.mesh.index_count
                        && part.instances.end as usize <= self.transforms.len()
                }),
                "invalid plant range"
            );
        }
        self.buffer.write(queue, self.transforms, &[])
    }

    /// Draws the solid plants, into a shadow map also the faded ones, and into
    /// the cover of the rain all.
    pub(in crate::preview::gpu) fn draw(
        &self,
        pass: &mut RenderPass<'_>,
        pipeline: &RenderPipeline,
        target: PlantPass,
    ) {
        self.bind(pass, pipeline);
        for draw in self.draws {
            if match target {
                PlantPass::Color => !draw.out_of_view && draw.opacity >= 1.,
                PlantPass::Shadow => !draw.out_of_view,
                PlantPass::RainCover => true,
            } {
                encode(pass, draw);
            }
        }
    }

    /// Plants that are mixed with the scene behind them, with their positions.
    pub(super) fn fading(&'a self) -> impl Iterator<Item = (Vec3, &'a PlantDraw<'a>)> {
        self.draws.iter().filter_map(|draw| {
            let part = draw.parts.first()?;
            let instance = self.transforms.get(part.instances.start as usize)?;
            (!draw.out_of_view && draw.opacity > 0. && draw.opacity < 1.)
                .then(|| (instance.position(), draw))
        })
    }

    /// Mixes the nearest surface of a plant with the scene. The first pass leaves
    /// only its depth, so branches do not show through the leaves.
    pub(super) fn draw_fading(
        &self,
        pass: &mut RenderPass<'_>,
        pipelines: &PlantPipelines,
        draw: &PlantDraw<'_>,
    ) {
        set_opacity(pass, draw.opacity);
        for pipeline in &pipelines.fading {
            self.bind(pass, pipeline);
            encode(pass, draw);
        }
    }

    fn bind(&self, pass: &mut RenderPass<'_>, pipeline: &RenderPipeline) {
        pass.set_vertex_buffer(1, self.buffer.buffer.slice(..));
        self.buffer.bind_billboards(pass, pipeline);
    }
}

fn encode(pass: &mut RenderPass<'_>, draw: &PlantDraw<'_>) {
    pass.set_vertex_buffer(0, draw.mesh.vertices.slice(..));
    pass.set_index_buffer(draw.mesh.indices.slice(..), IndexFormat::Uint32);
    let [bark, atlas] = &draw.mesh.textures;
    for part in draw.parts {
        let texture = if part.bark { bark } else { atlas };
        if let Some(texture) = texture.as_ref().filter(|_| !part.indices.is_empty()) {
            pass.set_bind_group(1, &texture.binding, &[]);
            pass.draw_indexed(part.indices.clone(), 0, part.instances.clone());
        }
    }
}

pub(super) struct PlantPipelines {
    pub color: RenderPipeline,
    pub shadow: RenderPipeline,
    /// Depth of the nearest surface, then its color.
    pub fading: [RenderPipeline; 2],
}

impl PlantPipelines {
    pub fn new(
        device: &SampledDevice<'_>,
        shader: &ShaderModule,
        color: &PipelineLayout,
        (depth, bias): (&PipelineLayout, DepthBiasState),
    ) -> Self {
        let [_, transforms, billboards] = vertex_layouts(true);
        let layouts = [
            Some(VertexBufferLayout {
                array_stride: std::mem::size_of::<PlantVertex>() as u64,
                step_mode: VertexStepMode::Vertex,
                attributes: &vertex_attr_array![
                    0 => Float32x3, 8 => Float32x2, 1 => Float32x3, 2 => Float32x2, 9 => Float32x3
                ],
            }),
            transforms,
            billboards,
        ];
        let pipeline = |layout, entry, bias, mixing: Option<Mixing>| {
            let entries = (entry, "plant_vertex");
            scene_pipeline(device, layout, shader, entries, bias, &layouts, mixing)
        };
        Self {
            color: pipeline(color, "shaded_plant", None, None),
            shadow: pipeline(depth, "plant_shadow", Some(bias), None),
            fading: [DEPTH_ONLY, FADED]
                .map(|blend| pipeline(color, "shaded_plant", None, Some(blend.into()))),
        }
    }
}
