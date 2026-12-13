use super::{CameraView, COLOR, DEPTH};
use crate::preview::PreparedTexture;
use anyhow::{ensure, Context, Result};
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use std::{collections::BTreeMap, ops::Range};
use wgpu::{util::DeviceExt, *};

type TextureKey = (u32, u32, u64);

/// One live Swarm sprite in the coordinate frame of the lot camera.
pub struct ParticleSprite {
    pub key: (u32, u32, u64),
    pub position: [f32; 3],
    pub size: [f32; 2],
    pub rotation: f32,
    /// Original Swarm basis in lot space, world velocity rotated into the same frame, and authored stretch.
    pub velocity_basis: Option<ParticleVelocityBasis>,
    pub uv: [f32; 4],
    pub color: [f32; 4],
    /// Minimum-tier ParticleLight multiplier applied after sampling the atlas.
    pub light: Option<[f32; 3]>,
}

pub struct ParticleVelocityBasis {
    pub axes: [[f32; 3]; 2],
    pub velocity: [f32; 3],
    pub stretch: f32,
}

impl ParticleVelocityBasis {
    /// Camera-aligned Swarm basis. U increases opposite Q, V opposite P.
    pub fn camera_axes(camera: &CameraView) -> Result<[[f32; 3]; 2]> {
        let axes = Mat4::from_cols_array_2d(&camera.matrix).transpose();
        let right = axes
            .x_axis
            .truncate()
            .try_normalize()
            .context("invalid particle camera X axis")?;
        let up = axes
            .y_axis
            .truncate()
            .try_normalize()
            .context("invalid particle camera Y axis")?;
        Ok([(-right).to_array(), up.to_array()])
    }

    fn quad_axes(&self, size: [f32; 2], rotation: f32) -> (Vec3, Vec3) {
        let [a, b] = self.axes.map(Vec3::from_array);
        let velocity = Vec3::from_array(self.velocity);
        let u = velocity.dot(a);
        let v = velocity.dot(b);
        let speed = u.hypot(v);
        let (p, q) = if self.stretch > 0. && speed > 1e-6 {
            let p = (u * a + v * b) / speed;
            let q = (v * a - u * b) / speed;
            (p * (speed / self.stretch).max(1.), q)
        } else {
            (b, a)
        };
        // Apply the spin to the stretched axes, then scale by the sampled dimensions.
        let (p, q) = if rotation.abs() > 1e-6 {
            let (sin, cos) = rotation.sin_cos();
            (cos * p - sin * q, cos * q + sin * p)
        } else {
            (p, q)
        };
        (-q * (size[1] * 0.5), p * (size[0] * 0.5))
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Vertex {
    clip: [f32; 4],
    uv: [f32; 2],
    color: [f32; 4],
    light: [f32; 4],
}

/// Prepared GPU draws for the additive particle layer of the main color pass.
pub struct ParticlePass {
    pipeline: RenderPipeline,
    sampler: Sampler,
    images: BTreeMap<TextureKey, BindGroup>,
    vertices: Option<Buffer>,
    batches: Vec<(TextureKey, Range<u32>)>,
}

impl ParticlePass {
    /// Builds the non-depth-writing, straight-alpha additive Swarm pipeline.
    pub fn new(device: &Device) -> Self {
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("Swarm particle sprite"),
            source: ShaderSource::Wgsl(include_str!("particles.wgsl").into()),
        });
        let blend = BlendComponent {
            src_factor: BlendFactor::SrcAlpha,
            dst_factor: BlendFactor::One,
            operation: BlendOperation::Add,
        };
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("Swarm additive particles"),
            layout: None,
            vertex: VertexState {
                module: &shader,
                entry_point: Some("vertex"),
                compilation_options: Default::default(),
                buffers: &[Some(VertexBufferLayout {
                    array_stride: std::mem::size_of::<Vertex>() as u64,
                    step_mode: VertexStepMode::Vertex,
                    attributes: &vertex_attr_array![0 => Float32x4, 1 => Float32x2, 2 => Float32x4, 3 => Float32x4],
                })],
            },
            primitive: PrimitiveState::default(),
            depth_stencil: Some(DepthStencilState {
                format: DEPTH,
                depth_write_enabled: Some(false),
                depth_compare: Some(CompareFunction::LessEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(FragmentState {
                module: &shader,
                entry_point: Some("fragment"),
                compilation_options: Default::default(),
                targets: &[Some(ColorTargetState {
                    format: COLOR,
                    blend: Some(BlendState {
                        color: blend,
                        alpha: blend,
                    }),
                    write_mask: ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&SamplerDescriptor {
            label: Some("Swarm particle texture sampler"),
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..Default::default()
        });
        Self {
            pipeline,
            sampler,
            images: BTreeMap::new(),
            vertices: None,
            batches: Vec::new(),
        }
    }

    /// Prepares the current camera frame. Texture resources are reused across frames.
    pub fn prepare(
        &mut self,
        device: &Device,
        queue: &Queue,
        camera: &CameraView,
        sprites: &[ParticleSprite],
        images: &BTreeMap<TextureKey, PreparedTexture>,
    ) -> Result<()> {
        self.batches.clear();
        self.images.retain(|key, _| images.contains_key(key));
        if sprites.is_empty() {
            return Ok(());
        }
        let matrix = Mat4::from_cols_array_2d(&camera.matrix);
        let camera_basis = ParticleVelocityBasis {
            axes: ParticleVelocityBasis::camera_axes(camera)?,
            velocity: [0.; 3],
            stretch: 0.,
        };
        let mut vertices = Vec::new();
        for sprite in sprites {
            let image = images
                .get(&sprite.key)
                .context("particle image is missing")?;
            ensure!(
                image
                    .size
                    .iter()
                    .all(|&n| n > 0 && n <= device.limits().max_texture_dimension_2d),
                "particle image exceeds device dimensions"
            );
            if let std::collections::btree_map::Entry::Vacant(slot) = self.images.entry(sprite.key)
            {
                let texture = crate::gpu_texture::upload(device, queue, image, false);
                let view = texture.create_view(&Default::default());
                slot.insert(device.create_bind_group(&BindGroupDescriptor {
                    label: Some("Swarm particle texture"),
                    layout: &self.pipeline.get_bind_group_layout(0),
                    entries: &[
                        BindGroupEntry {
                            binding: 0,
                            resource: BindingResource::TextureView(&view),
                        },
                        BindGroupEntry {
                            binding: 1,
                            resource: BindingResource::Sampler(&self.sampler),
                        },
                    ],
                }));
            }
            let first = u32::try_from(vertices.len())?;
            let [u0, v0, u1, v1] = sprite.uv;
            let basis = sprite.velocity_basis.as_ref().unwrap_or(&camera_basis);
            let (x, y) = basis.quad_axes(sprite.size, sprite.rotation);
            let light = sprite.light.map_or([0.; 4], |[r, g, b]| [r, g, b, 1.]);
            let center = Vec3::from_array(sprite.position);
            let corners = [
                (-x + y, [u0, v0]),
                (x + y, [u1, v0]),
                (-x - y, [u0, v1]),
                (x - y, [u1, v1]),
            ];
            for index in [0, 2, 1, 1, 2, 3] {
                let (offset, uv) = corners[index];
                vertices.push(Vertex {
                    clip: (matrix * (center + offset).extend(1.)).to_array(),
                    uv,
                    color: sprite.color,
                    light,
                });
            }
            let end = u32::try_from(vertices.len())?;
            match self.batches.last_mut() {
                Some((key, range)) if *key == sprite.key => range.end = end,
                _ => self.batches.push((sprite.key, first..end)),
            }
        }
        let bytes = bytemuck::cast_slice(&vertices);
        if self
            .vertices
            .as_ref()
            .is_none_or(|v| v.size() < bytes.len() as u64)
        {
            self.vertices = Some(device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some("Swarm particle vertices"),
                contents: bytes,
                usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
            }));
        } else if let Some(vertices) = &self.vertices {
            queue.write_buffer(vertices, 0, bytes);
        }
        Ok(())
    }

    pub(super) fn draw(&self, pass: &mut RenderPass<'_>) {
        if self.batches.is_empty() {
            return;
        }
        pass.push_debug_group("Swarm additive particles");
        pass.set_pipeline(&self.pipeline);
        pass.set_vertex_buffer(
            0,
            self.vertices.as_ref().expect("prepared vertices").slice(..),
        );
        for (key, range) in &self.batches {
            pass.set_bind_group(0, &self.images[key], &[]);
            pass.draw(range.clone(), 0..1);
        }
        pass.pop_debug_group();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waterfall_velocity_sets_longitudinal_v_and_preserves_atlas_orientation() {
        let mut basis = ParticleVelocityBasis {
            axes: [Vec3::X.to_array(), Vec3::Y.to_array()],
            velocity: [3., 4., 50.],
            stretch: 2.5,
        };
        let (x, y) = basis.quad_axes([2., 1.], 0.);
        assert!(x.abs_diff_eq(Vec3::new(-0.4, 0.3, 0.), 1e-6));
        assert!(y.abs_diff_eq(Vec3::new(1.2, 1.6, 0.), 1e-6));
        basis.velocity = [1., 0., 0.];
        assert_eq!(basis.quad_axes([2., 1.], 0.), (0.5 * Vec3::Y, Vec3::X));
        basis.velocity = [0., 0., 100.];
        assert_eq!(basis.quad_axes([2., 1.], 0.), (-0.5 * Vec3::X, Vec3::Y));
    }

    #[test]
    fn spin_follows_stretch_and_precedes_the_atlas_aspect() -> Result<()> {
        let camera = CameraView::look_at([0., 0., 2.], [0.; 3], 1., [0.1, 10.])?;
        let basis = ParticleVelocityBasis {
            axes: ParticleVelocityBasis::camera_axes(&camera)?,
            velocity: [0., 6., 100.],
            stretch: 2.,
        };
        let (x, y) = basis.quad_axes([2., 4.], std::f32::consts::FRAC_PI_2);
        assert!(x.abs_diff_eq(-6. * Vec3::Y, 1e-5));
        assert!(y.abs_diff_eq(Vec3::X, 1e-5));
        Ok(())
    }
}
