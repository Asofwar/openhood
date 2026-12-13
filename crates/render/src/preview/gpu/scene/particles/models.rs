//! Animated MODL parts from Swarm. Geometry and textures are shared across
//! births. Only the instance matrices, animation inputs and clock change.

use super::ParticlePass;
use crate::preview::GpuImage;
use anyhow::{ensure, Context, Result};
use bytemuck::{Pod, Zeroable};
use oh_formats::rcol::{Mesh, ParticleAnimation};
use wgpu::{util::DeviceExt, *};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Vertex {
    position: [f32; 3],
    normal: [f32; 3],
    uv: [f32; 2],
    motion: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Instance {
    rows: [[f32; 4]; 3],
    controls: [f32; 4],
    direction_speed: [f32; 4],
}

pub(in super::super) fn layouts() -> [Option<VertexBufferLayout<'static>>; 2] {
    const VERTEX: [VertexAttribute; 4] = vertex_attr_array![
        0 => Float32x3, 1 => Float32x3, 2 => Float32x2, 3 => Float32x2
    ];
    const INSTANCE: [VertexAttribute; 5] = vertex_attr_array![
        4 => Float32x4, 5 => Float32x4, 6 => Float32x4, 7 => Float32x4, 8 => Float32x4
    ];
    [
        Some(VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex>() as u64,
            step_mode: VertexStepMode::Vertex,
            attributes: &VERTEX,
        }),
        Some(VertexBufferLayout {
            array_stride: std::mem::size_of::<Instance>() as u64,
            step_mode: VertexStepMode::Instance,
            attributes: &INSTANCE,
        }),
    ]
}

/// A resident ParticleAnim part. Cloning only shares the GPU handles.
#[derive(Clone)]
pub struct ParticleModel {
    image: GpuImage,
    vertices: Buffer,
    count: u32,
    direction_speed: [f32; 4],
}

pub struct ParticleModelDraw {
    model: ParticleModel,
    instance: Instance,
}

impl ParticleModel {
    pub fn upload(
        device: &Device,
        mesh: &Mesh,
        anim: &ParticleAnimation,
        image: GpuImage,
    ) -> Result<Self> {
        let range = &mesh
            .parts
            .get(anim.part)
            .context("missing ParticleAnim part")?
            .indices;
        let indices = mesh
            .indices
            .get(range.clone())
            .context("invalid ParticleAnim triangles")?;
        ensure!(
            !indices.is_empty() && indices.len() % 3 == 0,
            "empty or partial ParticleAnim triangles"
        );
        let count = u32::try_from(indices.len())?;
        ensure!(
            u64::from(count) * std::mem::size_of::<Vertex>() as u64
                <= device.limits().max_buffer_size,
            "ParticleAnim part exceeds GPU limits"
        );
        let mut vertices = Vec::with_capacity(indices.len());
        for &index in indices {
            let local = index
                .checked_sub(anim.first_vertex)
                .context("ParticleAnim index before part")?;
            let v = anim
                .vertices
                .get(local as usize)
                .context("ParticleAnim index outside part")?;
            let position = *mesh
                .positions
                .get(index as usize)
                .context("missing ParticleAnim position")?;
            ensure!(
                position
                    .into_iter()
                    .chain(v.normal)
                    .chain(v.uv)
                    .chain(v.motion)
                    .all(f32::is_finite),
                "nonfinite ParticleAnim vertex"
            );
            vertices.push(Vertex {
                position,
                normal: v.normal,
                uv: v.uv,
                motion: v.motion,
            });
        }
        let [x, y, z] = anim.material.direction;
        Ok(Self {
            image,
            vertices: device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some("Swarm model triangles"),
                usage: BufferUsages::VERTEX,
                contents: bytemuck::cast_slice(&vertices),
            }),
            count,
            direction_speed: [x, y, z, anim.material.speed],
        })
    }

    /// Rows include the full model scale and orientation in lot space.
    pub fn draw(
        &self,
        rows: [[f32; 4]; 3],
        [r, g, b, _]: [f32; 4],
        seconds: f32,
    ) -> ParticleModelDraw {
        ParticleModelDraw {
            model: self.clone(),
            instance: Instance {
                rows,
                controls: [r, g, b, seconds],
                direction_speed: self.direction_speed,
            },
        }
    }
}

#[derive(Default)]
pub(super) struct Models {
    instances: Option<Buffer>,
    batches: Vec<(ParticleModel, std::ops::Range<u32>)>,
}

impl ParticlePass {
    /// Replace the model list, including when only sprites survive this frame.
    pub fn prepare_models(
        &mut self,
        device: &Device,
        queue: &Queue,
        draws: Vec<ParticleModelDraw>,
    ) -> Result<()> {
        let models = &mut self.models;
        models.batches.clear();
        if draws.is_empty() {
            return Ok(());
        }
        let count = u32::try_from(draws.len())?;
        ensure!(
            u64::from(count) * std::mem::size_of::<Instance>() as u64
                <= device.limits().max_buffer_size,
            "Swarm instances exceed GPU limits"
        );
        let mut instances = Vec::with_capacity(draws.len());
        for (i, draw) in (0..count).zip(draws) {
            instances.push(draw.instance);
            match models.batches.last_mut() {
                Some((prev, range)) if prev.vertices == draw.model.vertices => range.end += 1,
                _ => models.batches.push((draw.model, i..i + 1)),
            }
        }
        let bytes = bytemuck::cast_slice(&instances);
        if let Some(buffer) = &models.instances {
            if buffer.size() >= bytes.len() as u64 {
                queue.write_buffer(buffer, 0, bytes);
                return Ok(());
            }
        }
        models.instances = Some(device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("Swarm model transforms"),
            contents: bytes,
            usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
        }));
        Ok(())
    }

    pub(in super::super) fn draw_models(
        &self,
        pass: &mut RenderPass<'_>,
        pipeline: &RenderPipeline,
    ) {
        if self.models.batches.is_empty() {
            return;
        }
        pass.set_pipeline(pipeline);
        pass.set_vertex_buffer(
            1,
            self.models
                .instances
                .as_ref()
                .expect("prepared models")
                .slice(..),
        );
        for (model, range) in &self.models.batches {
            pass.set_bind_group(1, &model.image.binding, &[]);
            pass.set_vertex_buffer(0, model.vertices.slice(..));
            pass.draw(0..model.count, range.clone());
        }
    }
}
