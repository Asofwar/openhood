//! Ghosts and holograms. Their surfaces are drawn after everything mixed with
//! the scene, write depth like solid ones and show a tinted, slightly bent copy
//! of the scene inside a bright rim. Only the rim takes part in the bloom.
use super::super::samples::SampledDevice;
use super::{vertex_layouts, CameraView, GpuMesh, PreviewRenderer, SimParts, COLOR, DEPTH};
use crate::preview::{GpuImage, PreparedTexture, Skinning, Vertex};
use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use wgpu::*;

/// The surfaces that have a look of their own on a ghost.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum GhostSurface {
    /// Skin and clothes.
    Body,
    /// The body of a horse, whose noise does not flicker.
    Horse,
    /// The coat of a cat or a dog.
    Fur,
    /// Hair and eyelashes.
    Hair,
    Eyes,
}

const SURFACES: usize = 5;

impl GhostSurface {
    fn entry(self) -> &'static str {
        match self {
            Self::Body => "ghost_body",
            Self::Horse => "ghost_horse",
            Self::Fur => "ghost_fur",
            Self::Hair => "ghost_hair",
            Self::Eyes => "ghost_eyes",
        }
    }
}

/// The material of one kind of ghost.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GhostMaterial {
    /// The two colors of the rim.
    pub colors: [[f32; 3]; 2],
    /// How far the scene loses its color, how far the shape and the noise bend
    /// it, and how far the noise frays the rim.
    pub filter: [f32; 4],
    /// Noise tiles per meter, its climb in meters per second and its jitter.
    pub noise: [f32; 4],
    /// The tint of the scene once it lost its color.
    pub filter_color: [f32; 3],
    /// Added to the height above the ground, over which a ghost fades in.
    pub lift: f32,
    /// How much faster the coat of a small animal fades in with the height.
    pub fur_scale: f32,
}

/// What moves a ghost apart from its pose.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GhostFrame {
    /// The side and forward axes of the model in the lot, added up.
    pub across: [f32; 3],
    /// The upward axis of the model in the lot.
    pub up: [f32; 3],
    /// Scaled game time.
    pub game_seconds: f32,
    /// Time that goes on while the game is paused.
    pub real_seconds: f32,
}

impl Default for GhostFrame {
    fn default() -> Self {
        Self {
            across: [1., 0., 1.],
            up: [0., 1., 0.],
            game_seconds: 0.,
            real_seconds: 0.,
        }
    }
}

impl GhostFrame {
    /// The jump of the noise, in tiles before its scale: eight a second of
    /// game time and five a second of real time.
    fn jitter(&self) -> [f32; 2] {
        let step = |rate: f64, seconds: f32| (rate * f64::from(seconds) + 0.5).floor();
        let steps = step(8., self.game_seconds) + step(5., self.real_seconds);
        [steps.sin() as f32, (steps + 123.56).sin() as f32]
    }
}

/// The ghost look of one mesh and the parts that take part in it.
pub(in crate::preview::gpu) struct Ghost {
    material: GhostMaterial,
    pub(in crate::preview::gpu) frame: GhostFrame,
    /// The parts that keep their own material.
    pub(in crate::preview::gpu) solid: SimParts,
    /// Part, surface and whether it shows its back faces.
    parts: Vec<(usize, GhostSurface, bool)>,
    /// The vertices before the pose, whose normals give the glow of the eyes.
    rest: Buffer,
    noise: GpuImage,
    uniform: Buffer,
}

impl GpuMesh {
    /// Draws the named parts as a ghost of this material from the next frame
    /// on. The other parts keep theirs, and the shadow stays as it is.
    pub fn set_ghost(
        &mut self,
        device: &Device,
        material: GhostMaterial,
        noise: &GpuImage,
        parts: &[(usize, GhostSurface)],
        skin: Option<&Skinning>,
    ) {
        if self.sim.is_none() {
            self.set_sim(&[], &[]);
        }
        let Some(sim) = &self.sim else { return };
        let keep = |list: &[usize]| {
            let ghost = |part: &usize| parts.iter().any(|(ghost, _)| ghost == part);
            list.iter().copied().filter(|part| !ghost(part)).collect()
        };
        self.ghost = Some(Ghost {
            material,
            frame: GhostFrame::default(),
            solid: SimParts {
                body: keep(&sim.body),
                hair: keep(&sim.hair),
                two_sided: keep(&sim.two_sided),
            },
            parts: parts
                .iter()
                .filter(|(part, _)| *part < self.draws.len())
                .map(|&(part, kind)| (part, kind, sim.two_sided.contains(&part)))
                .collect(),
            rest: skin.map_or(&self.vertex, Skinning::source).clone(),
            noise: noise.clone(),
            uniform: device.create_buffer(&BufferDescriptor {
                label: Some("Ghost material"),
                size: size_of::<Uniform>() as u64,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
        });
    }

    /// Gives every part its own material back.
    pub fn clear_ghost(&mut self) {
        self.ghost = None;
    }

    /// Updates the place and the clocks of the ghost look, if there is one.
    pub fn set_ghost_frame(&mut self, frame: GhostFrame) {
        if let Some(ghost) = &mut self.ghost {
            ghost.frame = frame;
        }
    }

    pub(super) fn visible_ghost(&self, camera: &CameraView) -> Option<&Ghost> {
        let ghost = self.ghost.as_ref()?;
        // A pose may turn the model about any point within its bounds.
        let radius = 2. * (self.radius + self.center.length());
        camera
            .sphere_visible(self.place.to_array(), radius)
            .then_some(ghost)
    }
}

impl PreviewRenderer {
    /// Uploads the noise of a ghost material. Its values are no colors.
    pub fn upload_ghost_noise(
        &self,
        device: &Device,
        queue: &Queue,
        data: &PreparedTexture,
    ) -> GpuImage {
        self.upload_baked_lot_image(device, queue, data)
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniform {
    colors: [[f32; 4]; 2],
    filter: [f32; 4],
    noise: [f32; 4],
    /// RGB, then the opacity.
    filter_color: [f32; 4],
    /// The base of the model, then the lift.
    origin: [f32; 4],
    /// The side axes, then the scale of the height over fur.
    across: [f32; 4],
    /// The upward axis, then the scaled game time.
    up: [f32; 4],
    /// The camera, then 1 for a target that holds linear colors.
    eye: [f32; 4],
    /// The sine and cosine of the lot's heading, then the jitter.
    yaw_jitter: [f32; 4],
    /// The first is 1 for a target whose alpha is the bloom mask.
    bloom: [f32; 4],
}

/// The view of one scene draw.
#[derive(Clone, Copy)]
pub(super) struct View<'a> {
    pub camera: &'a CameraView,
    pub yaw: [f32; 2],
    pub linear: bool,
    pub bloom: bool,
}

impl View<'_> {
    fn uniform(&self, mesh: &GpuMesh, ghost: &Ghost) -> Uniform {
        let GhostMaterial {
            colors,
            filter,
            noise,
            filter_color,
            lift,
            fur_scale,
        } = ghost.material;
        let extend = |rgb: [f32; 3], w: f32| Vec3::from_array(rgb).extend(w).to_array();
        let flag = |on: bool| f32::from(u8::from(on));
        let ([sin, cos], [u, v]) = (self.yaw, ghost.frame.jitter());
        Uniform {
            colors: colors.map(|rgb| extend(rgb, 0.)),
            filter,
            noise,
            filter_color: extend(filter_color, mesh.fade.unwrap_or(1.)),
            origin: mesh.place.extend(lift).to_array(),
            across: extend(ghost.frame.across, fur_scale),
            up: extend(ghost.frame.up, ghost.frame.game_seconds),
            eye: extend(self.camera.eye(), flag(self.linear)),
            yaw_jitter: [sin, cos, u, v],
            bloom: [flag(self.bloom), 0., 0., 0.],
        }
    }
}

pub(super) struct GhostPass {
    shader: ShaderModule,
    layout: PipelineLayout,
    material: BindGroupLayout,
    samplers: [Sampler; 2],
    /// By surface, then by whether back faces are shown. Made on first use.
    pipelines: [[Option<RenderPipeline>; 2]; SURFACES],
    bindings: Vec<BindGroup>,
}

impl GhostPass {
    pub fn new(
        device: &SampledDevice<'_>,
        preview: &PreviewRenderer,
        snapshot: &BindGroupLayout,
    ) -> Self {
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("Ghost surfaces"),
            source: ShaderSource::Wgsl(
                concat!(
                    include_str!("../../preview.wgsl"),
                    "\n",
                    include_str!("ghosts.wgsl")
                )
                .into(),
            ),
        });
        let sampler = |binding| BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::FRAGMENT,
            ty: BindingType::Sampler(SamplerBindingType::Filtering),
            count: None,
        };
        let material = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("Ghost material layout"),
            entries: &[
                BindGroupLayoutEntry {
                    binding: 0,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Buffer {
                        ty: BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: BufferSize::new(size_of::<Uniform>() as u64),
                    },
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 1,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Texture {
                        sample_type: TextureSampleType::Float { filterable: true },
                        view_dimension: TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                sampler(2),
                sampler(3),
            ],
        });
        let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("Ghost layout"),
            bind_group_layouts: &[
                Some(&preview.view_layout),
                Some(&preview.material_layout),
                Some(snapshot),
                Some(&material),
            ],
            immediate_size: 0,
        });
        let samplers = [AddressMode::Repeat, AddressMode::ClampToEdge].map(|mode| {
            device.create_sampler(&SamplerDescriptor {
                label: Some("Ghost sampler"),
                address_mode_u: mode,
                address_mode_v: mode,
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                mipmap_filter: MipmapFilterMode::Linear,
                ..Default::default()
            })
        });
        Self {
            shader,
            layout,
            material,
            samplers,
            pipelines: Default::default(),
            bindings: Vec::new(),
        }
    }

    fn pipeline(
        &self,
        device: &SampledDevice<'_>,
        surface: GhostSurface,
        two_sided: bool,
    ) -> RenderPipeline {
        let [vertices, instances, _] = vertex_layouts(false);
        let eyes = surface == GhostSurface::Eyes;
        let rest = eyes.then_some(VertexBufferLayout {
            array_stride: size_of::<Vertex>() as u64,
            step_mode: VertexStepMode::Vertex,
            attributes: &[VertexAttribute {
                format: VertexFormat::Float32x3,
                offset: std::mem::offset_of!(Vertex, normal) as u64,
                shader_location: 5,
            }],
        });
        device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("Ghost surface"),
            layout: Some(&self.layout),
            vertex: VertexState {
                module: &self.shader,
                entry_point: Some(if eyes { "ghost_eye_vertex" } else { "vertex" }),
                compilation_options: Default::default(),
                buffers: &[vertices, instances, rest],
            },
            primitive: PrimitiveState {
                cull_mode: (!two_sided).then_some(Face::Back),
                ..Default::default()
            },
            depth_stencil: Some(DepthStencilState {
                format: DEPTH,
                depth_write_enabled: Some(true),
                depth_compare: Some(CompareFunction::LessEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(FragmentState {
                module: &self.shader,
                entry_point: Some(surface.entry()),
                compilation_options: Default::default(),
                targets: &[Some(COLOR.into())],
            }),
            multiview_mask: None,
            cache: None,
        })
    }

    pub fn prepare(
        &mut self,
        (device, queue): (&SampledDevice<'_>, &Queue),
        ghosts: &[(&GpuMesh, &Ghost)],
        view: View<'_>,
    ) {
        self.bindings.clear();
        for &(mesh, ghost) in ghosts {
            for &(_, surface, two_sided) in &ghost.parts {
                let (row, side) = (surface as usize, usize::from(two_sided));
                if self.pipelines[row][side].is_none() {
                    self.pipelines[row][side] = Some(self.pipeline(device, surface, two_sided));
                }
            }
            let uniform = view.uniform(mesh, ghost);
            queue.write_buffer(&ghost.uniform, 0, bytemuck::bytes_of(&uniform));
            let [repeat, clamp] = &self.samplers;
            self.bindings
                .push(device.create_bind_group(&BindGroupDescriptor {
                    label: Some("Ghost material"),
                    layout: &self.material,
                    entries: &[
                        BindGroupEntry {
                            binding: 0,
                            resource: ghost.uniform.as_entire_binding(),
                        },
                        BindGroupEntry {
                            binding: 1,
                            resource: BindingResource::TextureView(&ghost.noise.view),
                        },
                        BindGroupEntry {
                            binding: 2,
                            resource: BindingResource::Sampler(repeat),
                        },
                        BindGroupEntry {
                            binding: 3,
                            resource: BindingResource::Sampler(clamp),
                        },
                    ],
                }));
        }
    }

    pub fn draw(
        &self,
        pass: &mut RenderPass<'_>,
        preview: &PreviewRenderer,
        snapshot: &BindGroup,
        ghosts: &[(&GpuMesh, &Ghost)],
    ) {
        pass.set_bind_group(0, &preview.view, &[]);
        pass.set_bind_group(2, snapshot, &[]);
        for (&(mesh, ghost), binding) in ghosts.iter().zip(&self.bindings) {
            pass.set_bind_group(3, binding, &[]);
            pass.set_vertex_buffer(0, mesh.vertex.slice(..));
            pass.set_vertex_buffer(1, preview.surface_instance(mesh).slice(..));
            pass.set_vertex_buffer(2, ghost.rest.slice(..));
            pass.set_index_buffer(mesh.triangles.slice(..), IndexFormat::Uint32);
            for &(part, surface, two_sided) in &ghost.parts {
                let pipeline = &self.pipelines[surface as usize][usize::from(two_sided)];
                let Some(pipeline) = pipeline.as_ref().filter(|_| mesh.has_solid_part(part)) else {
                    continue;
                };
                pass.set_pipeline(pipeline);
                pass.set_bind_group(1, preview.solid_binding(mesh, part, false), &[]);
                pass.draw_indexed(mesh.draws[part].clone(), 0, 0..1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_noise_jumps_with_both_clocks_and_rests_between_the_steps() {
        let jitter = |game_seconds, real_seconds| {
            GhostFrame {
                game_seconds,
                real_seconds,
                ..Default::default()
            }
            .jitter()
        };
        let start = jitter(0., 0.);
        assert_eq!(start, [0., (123.56f64).sin() as f32]);
        assert_eq!(jitter(0.05, 0.05), start);
        // An eighth of a second of game time and a fifth of real time are one step.
        let next = [1f64.sin() as f32, (124.56f64).sin() as f32];
        assert_eq!(jitter(0.125, 0.), next);
        assert_eq!(jitter(0., 0.2), next);
    }
}
