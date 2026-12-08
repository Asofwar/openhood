use std::{collections::BTreeMap, sync::Arc};

use anyhow::{ensure, Result};
use glam::Vec3;
use wgpu::{util::DeviceExt, *};

use super::{
    view::{CameraView, Instance, FOV_Y},
    PixelLayout, PreparedMesh, PreparedTexture, Vertex,
};
use crate::character_material::{ComposedMaterial, ComposedTexture, Map, MaterialSlot};
use crate::gpu_texture::{image, upload};

mod scene;
mod skinning;
pub use scene::{
    PendingSceneTiming, SceneBatches, SceneInstances, SceneLight, SceneRenderer, SceneTimes,
    StaticBatch,
};
pub use skinning::{Influence, Skinning, SkinningPipeline};

const COLOR: TextureFormat = TextureFormat::Rgba8Unorm;
const DEPTH: TextureFormat = TextureFormat::Depth24Plus;
const ATTRIBUTES: [VertexAttribute; 3] =
    vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x2];
const INSTANCE_ATTRIBUTES: [VertexAttribute; 2] =
    vertex_attr_array![3 => Float32x4, 4 => Float32x2];

/// Orbit controls around a model's bounds.
#[derive(Debug)]
pub struct OrbitCamera {
    yaw: f32,
    pitch: f32,
    zoom: f32,
}

impl Default for OrbitCamera {
    fn default() -> Self {
        Self {
            yaw: 0.65,
            pitch: 0.38,
            zoom: 1.0,
        }
    }
}

impl OrbitCamera {
    /// Applies pointer movement in logical pixels.
    pub fn orbit(&mut self, dx: f32, dy: f32) {
        self.yaw = (self.yaw - dx * 0.009).rem_euclid(std::f32::consts::TAU);
        self.pitch = (self.pitch + dy * 0.009).clamp(-1.5, 1.5);
    }

    /// Applies scroll input in logical pixels.
    pub fn zoom(&mut self, scroll: f32) {
        self.zoom = (self.zoom * (-scroll * 0.0025).exp()).clamp(0.45, 4.0);
    }

    fn eye(&self, aspect: f32, center: Vec3, radius: f32) -> (Vec3, f32) {
        let direction = Vec3::new(
            self.yaw.sin() * self.pitch.cos(),
            self.pitch.sin(),
            self.yaw.cos() * self.pitch.cos(),
        );
        let half_angle = (FOV_Y * 0.5).min((aspect * (FOV_Y * 0.5).tan()).atan());
        let distance = radius * self.zoom / (half_angle.sin() * 0.9);
        (center + distance * direction, distance)
    }

    /// Frames the scene bounds and returns the camera used for drawing and culling.
    pub fn view(&self, size: [u32; 2], center: [f32; 3], radius: f32) -> CameraView {
        let aspect = size[0] as f32 / size[1] as f32;
        let center = Vec3::from_array(center);
        let (eye, distance) = self.eye(aspect, center, radius);
        let far = distance + 2.0 * radius;
        CameraView::perspective(eye, center, aspect, 0.005 * radius, far)
    }
}

/// Model geometry and material bindings resident on the GPU.
pub struct GpuMesh {
    vertex: Buffer,
    triangles: Buffer,
    lines: Buffer,
    materials: GpuMaterials,
    part_images: Vec<Option<usize>>,
    draws: Vec<std::ops::Range<u32>>,
    center: Vec3,
    radius: f32,
}

impl GpuMesh {
    /// Returns the mesh buffers and the material payload referenced by this mesh.
    /// The material payload can be shared by multiple meshes.
    pub fn payload_bytes(&self) -> u64 {
        self.vertex.size()
            + self.triangles.size()
            + self.lines.size()
            + self.materials.payload_bytes
    }

    /// Returns the world-space eye used to draw this mesh at the given viewport size.
    pub fn camera_eye(&self, camera: &OrbitCamera, [width, height]: [u32; 2]) -> [f32; 3] {
        camera
            .eye(width as f32 / height as f32, self.center, self.radius)
            .0
            .to_array()
    }
}

/// Color bindings shared by the detail levels of a model.
#[derive(Clone)]
pub struct GpuMaterials {
    bindings: Arc<[BindGroup]>,
    payload_bytes: u64,
    _composed: Arc<[Arc<ComposedMaterial>]>,
    _terrain: Option<Arc<ComposedTexture>>,
}

/// One uploaded color image that can be shared across models or detail levels.
pub struct GpuImage(BindGroup, u64);

/// Draws a batch in one call or issues one draw for each object using identical transforms.
#[derive(Clone, Copy, Default)]
pub enum InstanceSubmission {
    #[default]
    Batched,
    Individual,
}

/// Reusable vertex buffer for the instance transforms in one frame.
pub struct InstanceBuffer {
    buffer: Buffer,
    capacity: usize,
}

impl InstanceBuffer {
    /// Allocates room for up to the given number of instances.
    pub fn new(device: &Device, capacity: usize) -> Result<Self> {
        let size = (capacity.max(1) as u64)
            .checked_mul(std::mem::size_of::<Instance>() as u64)
            .filter(|&size| size <= device.limits().max_buffer_size)
            .ok_or_else(|| anyhow::anyhow!("instance buffer exceeds the GPU limit"))?;
        let buffer = device.create_buffer(&BufferDescriptor {
            label: Some("Lot instance transforms"),
            size,
            usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Ok(Self { buffer, capacity })
    }

    /// Returns the number of bytes reserved by the buffer.
    pub fn bytes(&self) -> u64 {
        self.buffer.size()
    }

    fn write(
        &self,
        queue: &Queue,
        transforms: &[Instance],
        batches: &[InstanceBatch<'_>],
    ) -> Result<()> {
        ensure!(
            transforms.len() <= self.capacity,
            "instance capacity exceeded"
        );
        ensure!(
            batches
                .iter()
                .all(|batch| batch.instances.start < batch.instances.end
                    && batch.instances.end as usize <= transforms.len()),
            "invalid instance batch range"
        );
        if !transforms.is_empty() {
            queue.write_buffer(&self.buffer, 0, bytemuck::cast_slice(transforms));
        }
        Ok(())
    }
}

/// One mesh and a contiguous range of its transforms in the frame.
pub struct InstanceBatch<'a> {
    pub mesh: &'a GpuMesh,
    pub instances: std::ops::Range<u32>,
}

/// Color and depth attachments for the model viewport.
pub struct RenderTarget {
    pub color: TextureView,
    depth: TextureView,
    pub size: [u32; 2],
}

impl RenderTarget {
    /// Allocates the viewport's color and depth at the given physical size.
    pub fn new(device: &Device, size: [u32; 2]) -> Self {
        let color = image(
            device,
            size,
            COLOR,
            TextureUsages::RENDER_ATTACHMENT
                | TextureUsages::TEXTURE_BINDING
                | TextureUsages::COPY_SRC,
        );
        let depth = image(device, size, DEPTH, TextureUsages::RENDER_ATTACHMENT);
        Self {
            color: color.create_view(&TextureViewDescriptor::default()),
            depth: depth.create_view(&TextureViewDescriptor::default()),
            size,
        }
    }
}

/// Two wgpu draw pipelines that share geometry and texture bindings.
pub struct PreviewRenderer {
    filled: RenderPipeline,
    wire: RenderPipeline,
    matrix: Buffer,
    view: BindGroup,
    material_layout: BindGroupLayout,
    sampler: Sampler,
    neutral: BindGroup,
    identity: Buffer,
}

enum Draw<'a> {
    Wire(&'a GpuMesh),
    Solid(&'a GpuMesh, Option<&'a [usize]>),
    Instances(&'a InstanceBuffer, &'a [InstanceBatch<'a>]),
}

impl PreviewRenderer {
    /// Creates the lit triangle pipeline and portable line-list pipeline.
    pub fn new(device: &Device, queue: &Queue) -> Self {
        let matrix = device.create_buffer(&BufferDescriptor {
            label: Some("Preview camera"),
            size: 64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let view_layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("Preview view layout"),
            entries: &[BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::VERTEX,
                ty: BindingType::Buffer {
                    ty: BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: BufferSize::new(64),
                },
                count: None,
            }],
        });
        let view = device.create_bind_group(&BindGroupDescriptor {
            label: Some("Preview view"),
            layout: &view_layout,
            entries: &[BindGroupEntry {
                binding: 0,
                resource: matrix.as_entire_binding(),
            }],
        });
        let material_layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("Preview material layout"),
            entries: &[
                BindGroupLayoutEntry {
                    binding: 0,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Texture {
                        sample_type: TextureSampleType::Float { filterable: true },
                        view_dimension: TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 1,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Sampler(SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let sampler = device.create_sampler(&SamplerDescriptor {
            label: Some("Preview diffuse sampler"),
            address_mode_u: AddressMode::Repeat,
            address_mode_v: AddressMode::Repeat,
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..Default::default()
        });
        let neutral = material(
            device,
            queue,
            &material_layout,
            &sampler,
            &PreparedTexture {
                size: [1, 1],
                row_pitch: 4,
                layout: PixelLayout::Rgba8,
                data: vec![185, 193, 204, 255],
            },
        );
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("Preview shader"),
            source: ShaderSource::Wgsl(include_str!("preview.wgsl").into()),
        });
        let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("Preview pipeline layout"),
            bind_group_layouts: &[Some(&view_layout), Some(&material_layout)],
            immediate_size: 0,
        });
        let filled = pipeline(
            device,
            &layout,
            &shader,
            PrimitiveTopology::TriangleList,
            "surface",
        );
        let wire = pipeline(
            device,
            &layout,
            &shader,
            PrimitiveTopology::LineList,
            "wire",
        );
        let identity = device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("Preview identity transform"),
            contents: bytemuck::bytes_of(&Instance::IDENTITY),
            usage: BufferUsages::VERTEX,
        });
        Self {
            filled,
            wire,
            matrix,
            view,
            material_layout,
            sampler,
            neutral,
            identity,
        }
    }

    /// Uploads the images shared by all LODs.
    pub fn upload_images(
        &self,
        device: &Device,
        queue: &Queue,
        images: &[PreparedTexture],
    ) -> GpuMaterials {
        GpuMaterials {
            bindings: images
                .iter()
                .map(|image| material(device, queue, &self.material_layout, &self.sampler, image))
                .collect(),
            payload_bytes: images.iter().map(|image| image.data.len() as u64).sum(),
            _composed: Arc::from([]),
            _terrain: None,
        }
    }

    /// Uploads one sRGB image through the common BC or RGBA path.
    pub fn upload_image(&self, device: &Device, queue: &Queue, data: &PreparedTexture) -> GpuImage {
        GpuImage(
            material(device, queue, &self.material_layout, &self.sampler, data),
            data.data.len() as u64,
        )
    }

    /// Creates indexed material slots from already uploaded color images.
    pub fn bind_images<'a>(&self, images: impl IntoIterator<Item = &'a GpuImage>) -> GpuMaterials {
        let mut payload_bytes = 0;
        let bindings = images
            .into_iter()
            .map(|image| {
                payload_bytes += image.1;
                image.0.clone()
            })
            .collect();
        GpuMaterials {
            bindings,
            payload_bytes,
            _composed: Arc::from([]),
            _terrain: None,
        }
    }

    /// Binds composed color maps by part and variant. Unfilled draws use the neutral material.
    ///
    /// The returned bindings hold the composed textures and their budget reservations.
    pub fn bind_character_colors(
        &self,
        device: &Device,
        materials: &[Arc<ComposedMaterial>],
        slots: &[MaterialSlot],
    ) -> Result<(GpuMaterials, Vec<Option<usize>>)> {
        let mut indices = BTreeMap::new();
        let mut bindings = Vec::new();
        let mut retained = Vec::new();
        for material in materials.iter().filter(|m| m.slot().map == Map::Color) {
            ensure!(
                indices.insert(material.slot(), bindings.len()).is_none(),
                "two composed maps target the same color slot"
            );
            bindings.push(material_binding(
                device,
                &self.material_layout,
                &self.sampler,
                material.texture(),
            ));
            retained.push(material.clone());
        }
        let part_images = slots
            .iter()
            .map(|slot| indices.get(slot).copied())
            .collect();
        Ok((
            GpuMaterials {
                bindings: bindings.into(),
                payload_bytes: retained.iter().map(|map| rgba_bytes(map.texture())).sum(),
                _composed: retained.into(),
                _terrain: None,
            },
            part_images,
        ))
    }

    /// Binds the composed terrain color at index zero and retains its GPU allocation.
    pub fn bind_terrain_color(&self, device: &Device, color: ComposedTexture) -> GpuMaterials {
        GpuMaterials {
            payload_bytes: rgba_bytes(color.texture()),
            bindings: Arc::from([material_binding(
                device,
                &self.material_layout,
                &self.sampler,
                color.texture(),
            )]),
            _composed: Arc::from([]),
            _terrain: Some(Arc::new(color)),
        }
    }

    /// Uploads one LOD and associates its draw ranges with existing images.
    pub fn upload(
        &self,
        device: &Device,
        mesh: &PreparedMesh,
        materials: &GpuMaterials,
        part_images: &[Option<usize>],
    ) -> Result<GpuMesh> {
        self.upload_mesh(device, mesh, materials, part_images, BufferUsages::VERTEX)
    }

    fn upload_mesh(
        &self,
        device: &Device,
        mesh: &PreparedMesh,
        materials: &GpuMaterials,
        part_images: &[Option<usize>],
        vertex_usage: BufferUsages,
    ) -> Result<GpuMesh> {
        ensure!(
            part_images.len() == mesh.parts.len()
                && part_images
                    .iter()
                    .flatten()
                    .all(|&index| index < materials.bindings.len()),
            "mesh draw ranges do not match the material bindings"
        );
        let buffer = |label, contents: &[u8], usage| {
            ensure!(
                contents.len() as u64 <= device.limits().max_buffer_size,
                "model buffer exceeds the GPU limit"
            );
            Ok(device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some(label),
                contents,
                usage,
            }))
        };
        let vertex = buffer(
            "Preview vertices",
            bytemuck::cast_slice(&mesh.vertices),
            vertex_usage,
        )?;
        let triangles = buffer(
            "Preview triangles",
            bytemuck::cast_slice(&mesh.triangles),
            BufferUsages::INDEX,
        )?;
        let lines = buffer(
            "Preview lines",
            bytemuck::cast_slice(&mesh.lines),
            BufferUsages::INDEX,
        )?;
        Ok(GpuMesh {
            vertex,
            triangles,
            lines,
            materials: materials.clone(),
            part_images: part_images.to_vec(),
            draws: mesh.parts.clone(),
            center: mesh.center.into(),
            radius: mesh.radius,
        })
    }

    /// Draws a frame into the off-screen viewport.
    pub fn draw(
        &self,
        device: &Device,
        queue: &Queue,
        target: &RenderTarget,
        mesh: &GpuMesh,
        camera: &OrbitCamera,
        wire: bool,
    ) {
        let view = camera.view(target.size, mesh.center.to_array(), mesh.radius);
        let draw = if wire {
            Draw::Wire(mesh)
        } else {
            Draw::Solid(mesh, None)
        };
        self.draw_frame(device, queue, target, &view, draw);
    }

    /// Draws the selected solid parts without rebuilding or uploading the mesh.
    pub fn draw_parts(
        &self,
        device: &Device,
        queue: &Queue,
        target: &RenderTarget,
        mesh: &GpuMesh,
        camera: &OrbitCamera,
        parts: &[usize],
    ) -> Result<()> {
        ensure!(
            parts.iter().all(|&index| index < mesh.draws.len()),
            "unknown mesh part"
        );
        let view = camera.view(target.size, mesh.center.to_array(), mesh.radius);
        self.draw_frame(device, queue, target, &view, Draw::Solid(mesh, Some(parts)));
        Ok(())
    }

    /// Uploads transforms once and draws one indexed call per material part of each batch.
    pub fn draw_instances(
        &self,
        device: &Device,
        queue: &Queue,
        target: &RenderTarget,
        view: &CameraView,
        instances: (&InstanceBuffer, &[Instance]),
        batches: &[InstanceBatch<'_>],
    ) -> Result<usize> {
        let (buffer, transforms) = instances;
        buffer.write(queue, transforms, batches)?;
        self.draw_frame(
            device,
            queue,
            target,
            view,
            Draw::Instances(buffer, batches),
        );
        Ok(batches.iter().map(|batch| batch.mesh.draws.len()).sum())
    }

    fn draw_frame(
        &self,
        device: &Device,
        queue: &Queue,
        target: &RenderTarget,
        view: &CameraView,
        draw: Draw<'_>,
    ) {
        queue.write_buffer(&self.matrix, 0, bytemuck::bytes_of(&view.matrix));
        let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor {
            label: Some("Preview commands"),
        });
        {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("Model preview"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &target.color,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Clear(Color {
                            r: 0.09,
                            g: 0.11,
                            b: 0.14,
                            a: 1.0,
                        }),
                        store: StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                    view: &target.depth,
                    depth_ops: Some(Operations {
                        load: LoadOp::Clear(1.0),
                        store: StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_bind_group(0, &self.view, &[]);
            match draw {
                Draw::Wire(mesh) => {
                    pass.set_vertex_buffer(0, mesh.vertex.slice(..));
                    pass.set_vertex_buffer(1, self.identity.slice(..));
                    pass.set_pipeline(&self.wire);
                    pass.set_bind_group(1, &self.neutral, &[]);
                    pass.set_index_buffer(mesh.lines.slice(..), IndexFormat::Uint32);
                    for draw in &mesh.draws {
                        pass.draw_indexed(draw.start * 2..draw.end * 2, 0, 0..1);
                    }
                }
                Draw::Solid(mesh, parts) => {
                    pass.set_vertex_buffer(1, self.identity.slice(..));
                    pass.set_pipeline(&self.filled);
                    self.draw_solid(&mut pass, mesh, parts, 0..1, InstanceSubmission::Batched);
                }
                Draw::Instances(buffer, batches) => {
                    pass.set_vertex_buffer(1, buffer.buffer.slice(..));
                    pass.set_pipeline(&self.filled);
                    for batch in batches {
                        self.draw_solid(
                            &mut pass,
                            batch.mesh,
                            None,
                            batch.instances.clone(),
                            InstanceSubmission::Batched,
                        );
                    }
                }
            }
        }
        queue.submit([encoder.finish()]);
    }

    fn draw_solid(
        &self,
        pass: &mut RenderPass<'_>,
        mesh: &GpuMesh,
        parts: Option<&[usize]>,
        instances: std::ops::Range<u32>,
        submission: InstanceSubmission,
    ) {
        pass.set_vertex_buffer(0, mesh.vertex.slice(..));
        pass.set_index_buffer(mesh.triangles.slice(..), IndexFormat::Uint32);
        let draw_part = |part: usize| {
            let binding = mesh.part_images[part]
                .map(|index| &mesh.materials.bindings[index])
                .unwrap_or(&self.neutral);
            pass.set_bind_group(1, binding, &[]);
            match submission {
                InstanceSubmission::Batched => {
                    pass.draw_indexed(mesh.draws[part].clone(), 0, instances.clone())
                }
                InstanceSubmission::Individual => {
                    for item in instances.clone() {
                        pass.draw_indexed(mesh.draws[part].clone(), 0, item..item + 1);
                    }
                }
            }
        };
        if let Some(parts) = parts {
            parts.iter().copied().for_each(draw_part);
        } else {
            (0..mesh.draws.len()).for_each(draw_part);
        }
    }
}

fn rgba_bytes(texture: &Texture) -> u64 {
    let size = texture.size();
    u64::from(size.width) * u64::from(size.height) * 4
}

fn pipeline(
    device: &Device,
    layout: &PipelineLayout,
    shader: &ShaderModule,
    topology: PrimitiveTopology,
    fragment: &str,
) -> RenderPipeline {
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some(fragment),
        layout: Some(layout),
        vertex: VertexState {
            module: shader,
            entry_point: Some("vertex"),
            compilation_options: Default::default(),
            buffers: &vertex_layouts(),
        },
        primitive: PrimitiveState {
            topology,
            ..Default::default()
        },
        depth_stencil: Some(DepthStencilState {
            format: DEPTH,
            depth_write_enabled: Some(true),
            depth_compare: Some(CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: MultisampleState::default(),
        fragment: Some(FragmentState {
            module: shader,
            entry_point: Some(fragment),
            compilation_options: Default::default(),
            targets: &[Some(COLOR.into())],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn vertex_layouts() -> [Option<VertexBufferLayout<'static>>; 2] {
    [
        Some(VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex>() as u64,
            step_mode: VertexStepMode::Vertex,
            attributes: &ATTRIBUTES,
        }),
        Some(VertexBufferLayout {
            array_stride: std::mem::size_of::<Instance>() as u64,
            step_mode: VertexStepMode::Instance,
            attributes: &INSTANCE_ATTRIBUTES,
        }),
    ]
}

fn material(
    device: &Device,
    queue: &Queue,
    layout: &BindGroupLayout,
    sampler: &Sampler,
    data: &PreparedTexture,
) -> BindGroup {
    let texture = upload(device, queue, data, true);
    material_binding(device, layout, sampler, &texture)
}

fn material_binding(
    device: &Device,
    layout: &BindGroupLayout,
    sampler: &Sampler,
    texture: &Texture,
) -> BindGroup {
    let view = texture.create_view(&TextureViewDescriptor::default());
    device.create_bind_group(&BindGroupDescriptor {
        label: Some("Preview diffuse material"),
        layout,
        entries: &[
            BindGroupEntry {
                binding: 0,
                resource: BindingResource::TextureView(&view),
            },
            BindGroupEntry {
                binding: 1,
                resource: BindingResource::Sampler(sampler),
            },
        ],
    })
}
