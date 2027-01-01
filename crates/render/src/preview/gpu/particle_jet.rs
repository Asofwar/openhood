//! ParticleJet uses the model's triangle list and a dedicated vertex stream.
//! Only visible jet owners need the extra instance data for the color pass.

use anyhow::{ensure, Context, Result};
use oh_formats::rcol::{JetMaterial, JetVertex, ParticleJet};
use wgpu::{util::DeviceExt, *};

use super::{
    samples::SampledDevice, CameraView, GpuMesh, PreviewRenderer, SceneInstances, COLOR, DEPTH,
};

type Vertex = [[f32; 4]; 11];
type Parameters = [[f32; 4]; 12];
pub(super) type Placement = [[f32; 4]; 4];

pub(super) struct Part {
    pub ordinal: usize,
    pub(super) base: i32,
    pub(super) additive: bool,
    pub(super) stream: Buffer,
    pub(super) binding: Option<BindGroup>,
    /// Material parameters and color ramp of a bound part.
    pub(super) inputs: Option<(Buffer, TextureView)>,
}

fn vertex(v: &JetVertex) -> Vertex {
    let [x, y, z] = v.origin;
    let [dx, dy, dz] = v.direction;
    [
        v.corner_clock,
        v.lifetime,
        v.speed,
        v.spin,
        v.ramp,
        x,
        y,
        z,
        dx,
        dy,
        dz,
    ]
}

fn parameters(m: &JetMaterial) -> Parameters {
    let flag = |enabled: bool| f32::from(u8::from(enabled));
    let vector = |[x, y, z]: [f32; 3], w| [x, y, z, w];
    let [x, y] = m.size_start;
    let [w, h] = m.size_end;
    [
        m.diffuse,
        m.timeline,
        m.births,
        vector(m.force, m.lifetime_override.unwrap_or_default()),
        vector(m.position, m.speed_stretch),
        vector(m.velocity, m.velocity_factor),
        [x, y, w, h],
        m.frames,
        [
            m.frames_per_second,
            m.random_start,
            flag(m.ramp.is_some()),
            flag(m.rotate),
        ],
        [
            flag(m.align),
            flag(m.across),
            flag(m.night_only),
            flag(m.always_on),
        ],
        m.dynamic_rate.unwrap_or_default(),
        [
            flag(m.dynamic_rate.is_some()),
            flag(m.lighting),
            m.direct_scale,
            m.bloom,
        ],
    ]
}

pub(super) fn layout_entries() -> [BindGroupLayoutEntry; 2] {
    [
        BindGroupLayoutEntry {
            binding: 12,
            visibility: ShaderStages::VERTEX_FRAGMENT,
            ty: BindingType::Buffer {
                ty: BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: BufferSize::new(size_of::<Parameters>() as u64),
            },
            count: None,
        },
        BindGroupLayoutEntry {
            binding: 13,
            visibility: ShaderStages::FRAGMENT,
            ty: BindingType::Texture {
                sample_type: TextureSampleType::Float { filterable: true },
                view_dimension: TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        },
    ]
}

pub(super) fn layout(device: &Device) -> BindGroupLayout {
    device.create_bind_group_layout(&BindGroupLayoutDescriptor {
        label: Some("ParticleJet material"),
        entries: &layout_entries(),
    })
}

/// Lengths of the view axes, which turn metres into clip units.
pub(super) fn projection_scale(camera: &CameraView) -> [f32; 4] {
    let [right, up] = [0, 1].map(|axis| camera.view_axes[axis].length());
    [right, up, 0., 0.]
}

pub(super) fn pipelines(
    device: &SampledDevice<'_>,
    shader: &ShaderModule,
    preview: &PreviewRenderer,
    lighting: &BindGroupLayout,
) -> [RenderPipeline; 2] {
    let layouts = (lighting, &preview.jet_layout);
    stream_pipelines(
        device,
        shader,
        preview,
        layouts,
        ["jet_vertex", "jet_fragment"],
    )
}

/// Blended and additive pipelines over the jet vertex stream.
pub(super) fn stream_pipelines(
    device: &SampledDevice<'_>,
    shader: &ShaderModule,
    preview: &PreviewRenderer,
    (lighting, material): (&BindGroupLayout, &BindGroupLayout),
    [vertex, fragment]: [&str; 2],
) -> [RenderPipeline; 2] {
    let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
        label: Some("ParticleJet layout"),
        bind_group_layouts: &[
            Some(&preview.view_layout),
            Some(&preview.material_layout),
            Some(lighting),
            Some(material),
        ],
        immediate_size: 0,
    });
    [BlendFactor::OneMinusSrcAlpha, BlendFactor::One].map(|dst_factor| {
        device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("ParticleJet"),
            layout: Some(&layout),
            vertex: VertexState {
                module: shader,
                entry_point: Some(vertex),
                compilation_options: Default::default(),
                buffers: &[
                    Some(VertexBufferLayout {
                        array_stride: size_of::<Vertex>() as u64,
                        step_mode: VertexStepMode::Vertex,
                        attributes: &vertex_attr_array![
                            0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4,
                            4 => Float32x4, 5 => Float32x4, 6 => Float32x4, 7 => Float32x4,
                            8 => Float32x4, 9 => Float32x4, 10 => Float32x4
                        ],
                    }),
                    Some(VertexBufferLayout {
                        array_stride: size_of::<Placement>() as u64,
                        step_mode: VertexStepMode::Instance,
                        attributes: &vertex_attr_array![
                            11 => Float32x4, 12 => Float32x4, 13 => Float32x4, 14 => Float32x4
                        ],
                    }),
                ],
            },
            primitive: PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(DepthStencilState {
                format: DEPTH,
                depth_write_enabled: Some(false),
                depth_compare: Some(CompareFunction::LessEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(FragmentState {
                module: shader,
                entry_point: Some(fragment),
                compilation_options: Default::default(),
                targets: &[Some(ColorTargetState {
                    format: COLOR,
                    blend: Some(BlendState {
                        color: BlendComponent {
                            src_factor: BlendFactor::SrcAlpha,
                            dst_factor,
                            operation: BlendOperation::Add,
                        },
                        alpha: BlendComponent {
                            src_factor: BlendFactor::Zero,
                            dst_factor: BlendFactor::One,
                            operation: BlendOperation::Add,
                        },
                    }),
                    write_mask: ColorWrites::COLOR,
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
    })
}

impl PreviewRenderer {
    /// Static GPU bytes beyond the model's shared index and material buffers.
    pub fn particle_jet_bytes(jets: &[ParticleJet]) -> u64 {
        jets.iter()
            .map(|jet| (size_of::<Vertex>() * jet.vertices.len() + size_of::<Parameters>()) as u64)
            .sum()
    }

    /// Attach only the selected ParticleJet ranges, leaving every ordinary
    /// material in the same mesh on its original color and depth pipelines.
    pub fn set_mesh_particle_jets(
        &self,
        device: &Device,
        mesh: &mut GpuMesh,
        jets: &[ParticleJet],
        ramps: &[Option<usize>],
    ) -> Result<()> {
        ensure!(
            jets.len() == ramps.len(),
            "missing particle jet ramp bindings"
        );
        let mut parts = Vec::with_capacity(jets.len());
        for (jet, &ramp) in jets.iter().zip(ramps) {
            let atlas = mesh
                .part_images
                .get(jet.part)
                .context("invalid particle jet part")?;
            ensure!(
                !jet.vertices.is_empty()
                    && (jet.first_vertex as usize)
                        .checked_add(jet.vertices.len())
                        .is_some_and(|n| n <= mesh.vertex_count),
                "invalid particle jet range"
            );
            let base = -i32::try_from(jet.first_vertex)?;
            let vertices: Vec<_> = jet.vertices.iter().map(vertex).collect();
            let stream = device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some("ParticleJet births"),
                contents: bytemuck::cast_slice(&vertices),
                usage: BufferUsages::VERTEX,
            });
            let mut inputs = None;
            let binding = if atlas.is_none() || (jet.material.ramp.is_some() && ramp.is_none()) {
                // Keep unbound quads out of the ordinary model pass as well.
                None
            } else {
                let view = match ramp {
                    Some(index) => {
                        &mesh
                            .materials
                            .bindings
                            .get(index)
                            .context("invalid jet color ramp")?
                            .view
                    }
                    None => &self.neutral_view,
                };
                let buffer = device.create_buffer_init(&util::BufferInitDescriptor {
                    label: Some("ParticleJet material parameters"),
                    contents: bytemuck::bytes_of(&parameters(&jet.material)),
                    usage: BufferUsages::UNIFORM,
                });
                let binding = device.create_bind_group(&BindGroupDescriptor {
                    label: Some("ParticleJet color and motion"),
                    layout: &self.jet_layout,
                    entries: &[
                        BindGroupEntry {
                            binding: 12,
                            resource: buffer.as_entire_binding(),
                        },
                        BindGroupEntry {
                            binding: 13,
                            resource: BindingResource::TextureView(view),
                        },
                    ],
                });
                inputs = Some((buffer, view.clone()));
                Some(binding)
            };
            parts.push(Part {
                ordinal: jet.part,
                base,
                additive: jet.material.additive,
                stream,
                binding,
                inputs,
            });
        }
        mesh.particle_jets = parts;
        Ok(())
    }

    pub(super) fn draw_particle_jets(
        &self,
        (device, queue): (&Device, &Queue),
        pass: &mut RenderPass<'_>,
        objects: &SceneInstances<'_>,
        camera: &CameraView,
        (pipelines, lighting): (&[RenderPipeline; 2], &BindGroup),
    ) -> Result<()> {
        let batches = objects
            .batches
            .iter()
            .filter(|batch| !batch.mesh.particle_jets.is_empty());
        let stride = size_of::<Placement>();
        let count: usize = batches.clone().map(|batch| batch.instances.len()).sum();
        let bytes = u64::try_from(count)?
            .checked_mul(stride as u64)
            .context("particle jet stream size")?;
        let Some(size) = BufferSize::new(bytes) else {
            return Ok(());
        };
        ensure!(
            bytes <= device.limits().max_buffer_size,
            "particle jet stream exceeds device limit"
        );
        let mut cache = self
            .jet_instances
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if cache.as_ref().is_some_and(|b| b.size() < bytes) {
            *cache = None;
        }
        let stream = cache.get_or_insert_with(|| {
            device.create_buffer(&BufferDescriptor {
                label: Some("Visible ParticleJet placements"),
                size: bytes,
                usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        let mut data = queue
            .write_buffer_with(stream, 0, size)
            .context("cannot stage particle jets")?;
        let axes = projection_scale(camera);
        let mut offset = 0;
        for batch in batches {
            let transforms =
                &objects.transforms[batch.instances.start as usize..batch.instances.end as usize];
            let start = offset;
            for instance in transforms {
                let [position, clock, control] = instance.jet_data();
                data.slice(offset..offset + stride)
                    .copy_from_slice(bytemuck::bytes_of(&[position, clock, control, axes]));
                offset += stride;
            }
            pass.set_vertex_buffer(1, stream.slice(start as u64..offset as u64));
            pass.set_index_buffer(batch.mesh.triangles.slice(..), IndexFormat::Uint32);
            for jet in &batch.mesh.particle_jets {
                let Some(binding) = &jet.binding else {
                    continue;
                };
                pass.set_pipeline(&pipelines[usize::from(jet.additive)]);
                pass.set_bind_group(0, &self.view, &[]);
                pass.set_bind_group(1, self.solid_binding(batch.mesh, jet.ordinal, false), &[]);
                pass.set_bind_group(2, lighting, &[]);
                pass.set_bind_group(3, binding, &[]);
                pass.set_vertex_buffer(0, jet.stream.slice(..));
                let indices = &batch.mesh.draws[jet.ordinal];
                let count = u32::try_from(transforms.len())?;
                if objects.individual_draws {
                    for i in 0..count {
                        pass.draw_indexed(indices.clone(), jet.base, i..i + 1);
                    }
                } else {
                    pass.draw_indexed(indices.clone(), jet.base, 0..count);
                }
            }
        }
        Ok(())
    }
}
