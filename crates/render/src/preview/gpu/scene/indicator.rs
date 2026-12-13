//! Refractive model parts on actor slots share one snapshot of the lit scene.
use super::{vertex_layouts, CameraView, GpuCube, GpuMesh, PreviewRenderer, COLOR, DEPTH};
use crate::gpu_texture::image;
use anyhow::{ensure, Result};
use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use oh_formats::rcol::IndicatorMaterial;
use wgpu::*;

/// One part of an authored indicator. All vectors use the scene camera's lot frame.
pub struct IndicatorDraw<'a> {
    pub mesh: &'a GpuMesh,
    pub part: usize,
    pub material: IndicatorMaterial,
    pub local: [[f32; 3]; 4],
    pub shader_seconds: f32,
    pub argb: u32,
    /// Room direction and direct color. Exterior parts use the scene sun.
    pub room_light: Option<([f32; 3], [f32; 3])>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Instance {
    axes: [[f32; 3]; 4],
    diffuse_fresnel: [f32; 4],
    specular_refraction: [f32; 4],
    eye: [f32; 3],
    light: [f32; 3],
    intensity: [f32; 3],
    yaw: [f32; 2],
}

fn animated_pose(local: [[f32; 3]; 4], phase: f32, bounce: f32) -> [[f32; 3]; 4] {
    let [x, y, z, offset] = local.map(Vec3::from_array);
    let (s, c) = phase.sin_cos();
    [x * s - z * c, y, x * c + z * s, offset + y * (c * bounce)].map(|v| v.to_array())
}

impl IndicatorDraw<'_> {
    /// The rigid slot rotates about the model origin. Enclose every phase
    /// before deciding whether this frame needs a refraction copy.
    pub fn visible(&self, camera: &CameraView) -> bool {
        let radius = self.mesh.radius + self.mesh.center.length() + self.material.bounce.abs();
        camera.sphere_visible(self.local[3], radius)
    }

    fn instance(&self, camera: &CameraView, sun: Vec3, yaw: [f32; 2]) -> Instance {
        let m = self.material;
        let [_, r, g, b] = self.argb.to_be_bytes();
        let tint = Vec3::from_array([r, g, b].map(f32::from)) / 255.;
        let (light, intensity) = self
            .room_light
            .unwrap_or((sun.to_array(), camera.sun_color()));
        Instance {
            axes: animated_pose(self.local, self.shader_seconds * m.rotation_speed, m.bounce),
            diffuse_fresnel: (Vec3::from_array(m.diffuse) * tint)
                .extend(m.fresnel)
                .to_array(),
            specular_refraction: Vec3::from_array(m.specular).extend(m.refraction).to_array(),
            eye: camera.eye(),
            light,
            intensity,
            yaw,
        }
    }
}

pub(super) struct IndicatorPass {
    pipeline: RenderPipeline,
    copy: Texture,
    binding: BindGroup,
    instances: Buffer,
}

impl IndicatorPass {
    pub fn new(device: &Device, preview: &PreviewRenderer, size: [u32; 2], count: usize) -> Self {
        let module = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("Actor indicator"),
            source: ShaderSource::Wgsl(include_str!("indicator.wgsl").into()),
        });
        let background = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("Indicator refraction layout"),
            entries: &[BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::FRAGMENT,
                ty: BindingType::Texture {
                    sample_type: TextureSampleType::Float { filterable: true },
                    view_dimension: TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("Indicator layout"),
            bind_group_layouts: &[
                Some(&preview.view_layout),
                Some(&preview.mirrors.cube_layout),
                Some(&background),
            ],
            immediate_size: 0,
        });
        let [vertices, ..] = vertex_layouts(false);
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("Refractive actor indicator"),
            layout: Some(&layout),
            vertex: VertexState {
                module: &module,
                entry_point: Some("vertex"),
                compilation_options: Default::default(),
                buffers: &[
                    vertices,
                    Some(VertexBufferLayout {
                        array_stride: std::mem::size_of::<Instance>() as u64,
                        step_mode: VertexStepMode::Instance,
                        attributes: &vertex_attr_array![
                            3 => Float32x3, 4 => Float32x3, 5 => Float32x3, 6 => Float32x3,
                            7 => Float32x4, 8 => Float32x4, 9 => Float32x3,
                            10 => Float32x3, 11 => Float32x3, 12 => Float32x2
                        ],
                    }),
                ],
            },
            primitive: PrimitiveState::default(),
            depth_stencil: Some(DepthStencilState {
                format: DEPTH,
                depth_write_enabled: Some(true),
                depth_compare: Some(CompareFunction::LessEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(FragmentState {
                module: &module,
                entry_point: Some("fragment"),
                compilation_options: Default::default(),
                targets: &[Some(COLOR.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        let (copy, binding) = Self::background(device, &pipeline, size);
        Self {
            pipeline,
            copy,
            binding,
            instances: Self::buffer(device, count),
        }
    }

    fn background(
        device: &Device,
        pipeline: &RenderPipeline,
        size: [u32; 2],
    ) -> (Texture, BindGroup) {
        let texture = image(
            device,
            size,
            COLOR,
            TextureUsages::COPY_DST | TextureUsages::TEXTURE_BINDING,
        );
        let binding = device.create_bind_group(&BindGroupDescriptor {
            label: Some("Indicator background"),
            layout: &pipeline.get_bind_group_layout(2),
            entries: &[BindGroupEntry {
                binding: 0,
                resource: BindingResource::TextureView(&texture.create_view(&Default::default())),
            }],
        });
        (texture, binding)
    }

    fn buffer(device: &Device, count: usize) -> Buffer {
        device.create_buffer(&BufferDescriptor {
            label: Some("Indicator instances"),
            size: (count * std::mem::size_of::<Instance>()) as u64,
            usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    pub fn prepare(
        &mut self,
        (device, queue): (&Device, &Queue),
        encoder: &mut CommandEncoder,
        source: &Texture,
        draws: &[IndicatorDraw<'_>],
        (camera, sun, yaw): (&CameraView, Vec3, [f32; 2]),
    ) -> Result<()> {
        let mut rows = Vec::with_capacity(draws.len());
        for draw in draws {
            ensure!(
                draw.part < draw.mesh.draws.len(),
                "invalid indicator mesh part"
            );
            rows.push(draw.instance(camera, sun, yaw));
        }
        if source.size() != self.copy.size() {
            (self.copy, self.binding) =
                Self::background(device, &self.pipeline, [source.width(), source.height()]);
        }
        let data = bytemuck::cast_slice(&rows);
        if self.instances.size() < data.len() as u64 {
            self.instances = Self::buffer(device, draws.len());
        }
        queue.write_buffer(&self.instances, 0, data);
        encoder.copy_texture_to_texture(
            source.as_image_copy(),
            self.copy.as_image_copy(),
            source.size(),
        );
        Ok(())
    }

    pub fn draw(
        &self,
        pass: &mut RenderPass<'_>,
        preview: &PreviewRenderer,
        cube: &GpuCube,
        draws: &[IndicatorDraw<'_>],
    ) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &preview.view, &[]);
        pass.set_bind_group(1, &cube.0, &[]);
        pass.set_bind_group(2, &self.binding, &[]);
        pass.set_vertex_buffer(1, self.instances.slice(..));
        for (idx, draw) in draws.iter().enumerate() {
            let mesh = draw.mesh;
            pass.set_vertex_buffer(0, mesh.vertex.slice(..));
            pass.set_index_buffer(mesh.triangles.slice(..), IndexFormat::Uint32);
            let index = idx as u32;
            pass.draw_indexed(mesh.draws[draw.part].clone(), 0, index..index + 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indicator_spins_and_bobs_in_its_own_slot_frame() {
        let pose = [[0., 1., 0.], [-1., 0., 0.], [0., 0., 1.], [10., 20., 30.]];
        let start = animated_pose(pose, 0., 0.25);
        assert_eq!(start, [[0., 0., -1.], pose[1], pose[0], [9.75, 20., 30.]]);
        let quarter = animated_pose(pose, std::f32::consts::FRAC_PI_2, 0.25);
        for (got, expected) in quarter.into_iter().zip(pose) {
            assert!(Vec3::from_array(got).abs_diff_eq(Vec3::from_array(expected), 1e-6));
        }
        assert_eq!(
            animated_pose(pose, std::f32::consts::PI, 0.25)[3],
            [10.25, 20., 30.]
        );
    }
}
