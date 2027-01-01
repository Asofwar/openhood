use super::super::samples::SampledDevice;
use super::{CameraView, COLOR, DEPTH};
use crate::preview::PreparedTexture;
use anyhow::{ensure, Context, Result};
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use std::{collections::BTreeMap, ops::Range};
use wgpu::{util::DeviceExt, *};

pub(super) mod fluid;
pub(super) mod models;
mod mosaic;
pub use fluid::ParticleFluid;
pub use models::{ParticleModel, ParticleModelDraw};

type TextureKey = (u32, u32, u64);
type StripVertex = ([f32; 3], [f32; 4]);
type Batch<T> = (TextureKey, (T, i32), Range<u32>);

/// How the colour of a sprite meets the picture behind it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ParticleBlend {
    Alpha,
    /// Blended only where something nearer hides the sprite.
    AlphaBehind,
    /// Blended over everything, near or far.
    AlphaOnTop,
    Additive,
    AdditiveBehind,
    AdditiveOnTop,
    /// Takes the colour away from the picture.
    Subtractive,
    /// Blended with this one opacity where the alpha reaches one fifth, nothing elsewhere.
    Clipped(f32),
    /// Unblended where the alpha exceeds one half, nothing elsewhere. Writes depth.
    Cutout,
    /// Shows the scene behind it, bent and tinted. Replaces the picture.
    Fluid(ParticleFluid),
}

/// One live Swarm sprite in the coordinate frame of the lot camera.
pub struct ParticleSprite {
    pub key: (u32, u32, u64),
    /// Adjacent sprites with different Swarm batch IDs require separate draws.
    pub batch_id: i32,
    pub position: [f32; 3],
    pub size: [f32; 2],
    pub rotation: f32,
    /// Original Swarm basis in lot space, world velocity rotated into the same frame, and authored stretch.
    pub velocity_basis: Option<ParticleVelocityBasis>,
    pub uv: [f32; 4],
    pub color: [f32; 4],
    /// Minimum-tier ParticleLight multiplier applied after sampling the atlas.
    pub light: Option<[f32; 3]>,
    pub blend: ParticleBlend,
    /// Two explicit edges in lot space. Sprites instead use the camera basis.
    pub ribbon: Option<[StripVertex; 4]>,
    /// Whether mirrors show it. The effects leave some of their groups out.
    pub reflected: bool,
}

/// What the axes of a sprite follow when another camera draws it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ParticleAlign {
    /// Nothing: the emitter sets them.
    Fixed,
    /// The axes of the camera.
    Camera,
    /// The second axis is fixed and the first one turns toward the camera.
    Upright,
}

pub struct ParticleVelocityBasis {
    pub axes: [[f32; 3]; 2],
    pub align: ParticleAlign,
    pub velocity: [f32; 3],
    pub stretch: f32,
}

impl ParticleVelocityBasis {
    /// Camera-aligned Swarm basis. U increases opposite Q, V opposite P.
    pub fn camera_axes(camera: &CameraView) -> Result<[[f32; 3]; 2]> {
        // An off-centre lens shifts the image without rotating billboards.
        let [right, up] = camera.view_axes;
        let right = right
            .try_normalize()
            .context("invalid particle camera X axis")?;
        let up = up
            .try_normalize()
            .context("invalid particle camera Y axis")?;
        Ok([(-right).to_array(), up.to_array()])
    }

    /// Axes of a sprite that turns around `up` for a camera that looks `forward`.
    pub fn upright_axes(up: Vec3, forward: Vec3) -> [[f32; 3]; 2] {
        let side = up.cross(forward);
        let side = side / (side.length() + 0.1);
        [side.to_array(), up.to_array()]
    }

    /// The same basis as `camera` sees it.
    fn seen_by(&self, camera: &CameraView) -> Result<Self> {
        let axes = match self.align {
            ParticleAlign::Fixed => self.axes,
            ParticleAlign::Camera => Self::camera_axes(camera)?,
            ParticleAlign::Upright => {
                Self::upright_axes(self.axes[1].into(), camera.direction().into())
            }
        };
        Ok(Self { axes, ..*self })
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

impl ParticleSprite {
    /// Whether the view of a mirror shows it. Objects are left out the same way.
    fn shows_in(&self, view: &CameraView) -> bool {
        let point = Vec3::from_array(self.position);
        let [min, max] = self.ribbon.map_or([point; 2], |corners| {
            let corners = corners.map(|(corner, _)| Vec3::from_array(corner));
            corners[1..]
                .iter()
                .fold([corners[0]; 2], |[min, max], &corner| {
                    [min.min(corner), max.max(corner)]
                })
        });
        view.aabb_visible([min.to_array(), max.to_array()])
    }

    /// Corners in the clip space of the view, or in lot space without one.
    fn vertices(
        &self,
        view: Option<&CameraView>,
        basis: Option<&ParticleVelocityBasis>,
        camera: &ParticleVelocityBasis,
        eye: Vec3,
    ) -> [Vertex; 6] {
        let [u0, v0, u1, v1] = self.uv;
        let light = match (self.blend, self.light) {
            // The clipped program always lights and reads its opacity here.
            (ParticleBlend::Clipped(opacity), light) => {
                let [r, g, b] = light.unwrap_or([1.; 3]);
                [r, g, b, opacity]
            }
            (_, Some([r, g, b])) => [r, g, b, 1.],
            (_, None) => [0.; 4],
        };
        let points = match self.ribbon {
            // The source stores the two ends of each cross section together.
            Some([a, b, c, d]) => [a, c, b, d],
            None => {
                let basis = basis.unwrap_or(camera);
                let (x, y) = basis.quad_axes(self.size, self.rotation);
                let center = Vec3::from_array(self.position);
                [-x + y, x + y, -x - y, x - y]
                    .map(|offset| ((center + offset).to_array(), self.color))
            }
        };
        let uv = [[u0, v0], [u1, v0], [u0, v1], [u1, v1]];
        // A sprite that faces the camera has one depth. Rounded at each corner
        // instead, two sprites at one place would cut through each other.
        // Lot space has no such depth: its Z is a direction of the world.
        // In a mirror depth grows from the glass, so each corner keeps its own.
        let facing = self.ribbon.is_none()
            && self.velocity_basis.is_none()
            && view.is_some_and(|view| !view.for_mirror);
        let matrix = view.map_or(Mat4::IDENTITY, |view| {
            Mat4::from_cols_array_2d(&view.matrix)
        });
        let center = matrix * Vec3::from_array(self.position).extend(1.);
        [0, 2, 1, 1, 2, 3].map(|i| {
            let (position, color) = points[i];
            let mut clip = matrix * Vec3::from_array(position).extend(1.);
            if facing {
                (clip.z, clip.w) = (center.z, center.w);
            }
            let light = match self.blend {
                // The refractive program has no light to multiply. It needs the view.
                ParticleBlend::Fluid(_) => (eye - Vec3::from_array(position)).extend(0.).into(),
                _ => light,
            };
            Vertex {
                clip: clip.to_array(),
                uv: uv[i],
                color,
                light,
            }
        })
    }
}

/// One blending with the three depth tests of the original.
struct DepthVariants {
    visible: RenderPipeline,
    behind: RenderPipeline,
    on_top: RenderPipeline,
}

/// The programs of all blends, for one count of samples.
pub(super) struct Pipelines {
    alpha: DepthVariants,
    additive: DepthVariants,
    subtractive: RenderPipeline,
    clipped: RenderPipeline,
    cutout: RenderPipeline,
}

impl Pipelines {
    /// `layout` is [`ParticlePass::atlas_layout`].
    pub fn new(device: &SampledDevice<'_>, layout: &BindGroupLayout) -> Self {
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("Swarm particle sprite"),
            source: ShaderSource::Wgsl(include_str!("particles.wgsl").into()),
        });
        let shared = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("Swarm particle layout"),
            bind_group_layouts: &[Some(layout)],
            immediate_size: 0,
        });
        // Without a blend the sprite is cut out and writes its depth.
        let pipeline = |label, entry_point, blend: Option<BlendComponent>, depth_compare| {
            device.create_render_pipeline(&RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&shared),
                vertex: VertexState {
                    module: &shader,
                    entry_point: Some("vertex"),
                    compilation_options: Default::default(),
                    buffers: &[Some(ParticlePass::vertex_layout())],
                },
                primitive: PrimitiveState::default(),
                depth_stencil: Some(DepthStencilState {
                    format: DEPTH,
                    depth_write_enabled: Some(blend.is_none()),
                    depth_compare: Some(depth_compare),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                fragment: Some(FragmentState {
                    module: &shader,
                    entry_point: Some(entry_point),
                    compilation_options: Default::default(),
                    targets: &[Some(ColorTargetState {
                        format: COLOR,
                        blend: blend.map(|blend| BlendState {
                            color: blend,
                            alpha: blend,
                        }),
                        write_mask: if blend.is_some() {
                            ColorWrites::ALL
                        } else {
                            ColorWrites::COLOR
                        },
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let blend = |dst_factor, operation| {
            Some(BlendComponent {
                src_factor: BlendFactor::SrcAlpha,
                dst_factor,
                operation,
            })
        };
        let over = blend(BlendFactor::OneMinusSrcAlpha, BlendOperation::Add);
        let visible = CompareFunction::LessEqual;
        let depth_variants = |label, blend| DepthVariants {
            visible: pipeline(label, "fragment", blend, visible),
            behind: pipeline(label, "fragment", blend, CompareFunction::GreaterEqual),
            on_top: pipeline(label, "fragment", blend, CompareFunction::Always),
        };
        Self {
            alpha: depth_variants("Swarm alpha particles", over),
            additive: depth_variants(
                "Swarm additive particles",
                blend(BlendFactor::One, BlendOperation::Add),
            ),
            subtractive: pipeline(
                "Swarm subtractive particles",
                "fragment",
                blend(BlendFactor::One, BlendOperation::ReverseSubtract),
                visible,
            ),
            clipped: pipeline("Swarm clipped particles", "clipped", over, visible),
            cutout: pipeline("Swarm cutout particles", "cutout", None, visible),
        }
    }
}

/// Prepared GPU draws for the particle layer of the main color pass.
pub struct ParticlePass {
    mosaic: mosaic::Pass,
    fluids: fluid::Materials,
    models: models::Models,
    pipelines: Pipelines,
    layout: BindGroupLayout,
    sampler: Sampler,
    images: BTreeMap<TextureKey, BindGroup>,
    /// Whether the cached images decode sRGB, for a target that holds linear colors.
    linear: bool,
    vertices: Option<Buffer>,
    batches: Vec<Batch<ParticleBlend>>,
    masks: Vec<Batch<u64>>,
    /// The sprites of this frame that a mirror shows.
    mirrored: Vec<ParticleSprite>,
}

/// The sprites of a [`ParticlePass`] as the view of a mirror sees them.
pub struct ReflectedParticles<'a> {
    particles: &'a ParticlePass,
    vertices: Buffer,
    batches: Vec<Batch<ParticleBlend>>,
}

impl ReflectedParticles<'_> {
    pub(super) fn draw(
        &self,
        pass: &mut RenderPass<'_>,
        pipelines: Option<&Pipelines>,
    ) -> Result<()> {
        let sprites = (&self.vertices, self.batches.as_slice());
        (self.particles).draw_sprites(pass, pipelines, None, sprites)
    }
}

fn append_batch<T: PartialEq>(
    batches: &mut Vec<Batch<T>>,
    texture: TextureKey,
    state: (T, i32),
    vertices: Range<u32>,
) {
    match batches.last_mut() {
        Some((key, previous, range)) if *key == texture && *previous == state => {
            range.end = vertices.end;
        }
        _ => batches.push((texture, state, vertices)),
    }
}

impl ParticlePass {
    pub(in crate::preview::gpu) fn atlas_layout(device: &Device) -> BindGroupLayout {
        let entry = |binding, ty| BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::FRAGMENT,
            ty,
            count: None,
        };
        device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("Swarm atlas bindings"),
            entries: &[
                entry(
                    0,
                    BindingType::Texture {
                        sample_type: TextureSampleType::Float { filterable: true },
                        view_dimension: TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                entry(1, BindingType::Sampler(SamplerBindingType::Filtering)),
            ],
        })
    }

    pub(in crate::preview::gpu) fn vertex_layout() -> VertexBufferLayout<'static> {
        const ATTRIBUTES: [VertexAttribute; 4] =
            vertex_attr_array![0 => Float32x4, 1 => Float32x2, 2 => Float32x4, 3 => Float32x4];
        VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex>() as u64,
            step_mode: VertexStepMode::Vertex,
            attributes: &ATTRIBUTES,
        }
    }

    /// All blends use the same textures and light.
    pub fn new(device: &Device) -> Self {
        let layout = Self::atlas_layout(device);
        let sampler = device.create_sampler(&SamplerDescriptor {
            label: Some("Swarm particle texture sampler"),
            // The strip of a ribbon repeats its image along the way.
            address_mode_u: AddressMode::Repeat,
            address_mode_v: AddressMode::Repeat,
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..Default::default()
        });
        Self {
            mosaic: mosaic::Pass::default(),
            fluids: fluid::Materials::default(),
            models: models::Models::default(),
            pipelines: Pipelines::new(&SampledDevice::single(device), &layout),
            layout,
            sampler,
            images: BTreeMap::new(),
            linear: false,
            vertices: None,
            batches: Vec::new(),
            masks: Vec::new(),
            mirrored: Vec::new(),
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
        self.prepare_with_masks(device, queue, camera, sprites, &[], images)
    }

    /// Pick-only sprites share the atlas cache but retain their full scene owner.
    pub fn prepare_with_masks(
        &mut self,
        device: &Device,
        queue: &Queue,
        camera: &CameraView,
        sprites: &[ParticleSprite],
        masks: &[(u64, ParticleSprite)],
        images: &BTreeMap<TextureKey, PreparedTexture>,
    ) -> Result<()> {
        self.batches.clear();
        self.masks.clear();
        self.mirrored.clear();
        self.fluids.begin(images);
        self.images.retain(|key, _| images.contains_key(key));
        // The game decodes sprite images from sRGB and applies the presentation
        // curve to the finished frame. Without that curve the target holds
        // display values, which the images store already.
        let linear = camera.gamma_curve().is_some();
        if self.linear != linear {
            self.images.clear();
            self.linear = linear;
        }
        if sprites.is_empty() && masks.is_empty() {
            return Ok(());
        }
        let camera_basis = ParticleVelocityBasis {
            axes: ParticleVelocityBasis::camera_axes(camera)?,
            align: ParticleAlign::Camera,
            velocity: [0.; 3],
            stretch: 0.,
        };
        let eye = Vec3::from(camera.eye());
        let mut vertices = Vec::new();
        for (sprite, owner) in sprites
            .iter()
            .map(|s| (s, None))
            .chain(masks.iter().map(|(id, s)| (s, Some(*id))))
        {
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
            // The pick shader needs the lot-space position for ray intersection.
            let view = owner.is_none().then_some(camera);
            let corners = sprite.vertices(view, sprite.velocity_basis.as_ref(), &camera_basis, eye);
            if let (ParticleBlend::Fluid(fluid), None) = (&sprite.blend, owner) {
                // A sprite nobody sees must not cost a copy of the scene.
                if fluid::out_of_view(&corners) {
                    continue;
                }
                let normal = images
                    .get(&fluid.normal)
                    .context("particle normal map is missing")?;
                self.fluids.load(
                    (device, queue),
                    &self.sampler,
                    (sprite.key, image),
                    (fluid.normal, normal),
                );
            } else if let std::collections::btree_map::Entry::Vacant(slot) =
                self.images.entry(sprite.key)
            {
                let texture = crate::gpu_texture::upload_levels(device, queue, image, linear, &[]);
                let view = texture.create_view(&Default::default());
                slot.insert(device.create_bind_group(&BindGroupDescriptor {
                    label: Some("Swarm particle texture"),
                    layout: &self.layout,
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
            vertices.extend(corners);
            let end = u32::try_from(vertices.len())?;
            if let Some(owner) = owner {
                append_batch(
                    &mut self.masks,
                    sprite.key,
                    (owner, sprite.batch_id),
                    first..end,
                );
            } else {
                append_batch(
                    &mut self.batches,
                    sprite.key,
                    (sprite.blend, sprite.batch_id),
                    first..end,
                );
            }
        }
        if vertices.is_empty() {
            return Ok(());
        }
        let fluids = self
            .batches
            .iter()
            .filter_map(|(_, (blend, _), _)| match blend {
                ParticleBlend::Fluid(fluid) => Some(fluid),
                _ => None,
            });
        self.fluids.finish(device, queue, fluids);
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

    /// Keeps the sprites of the prepared frame for [`Self::reflected`].
    /// Refractive ones are left out: a mirror has no copy of the scene for them.
    pub fn keep_for_mirrors(&mut self, mut sprites: Vec<ParticleSprite>) {
        sprites
            .retain(|sprite| sprite.reflected && !matches!(sprite.blend, ParticleBlend::Fluid(_)));
        self.mirrored = sprites;
    }

    /// The kept sprites for the `view` of a mirror, if it shows any.
    pub fn reflected(
        &self,
        device: &Device,
        view: &CameraView,
    ) -> Result<Option<ReflectedParticles<'_>>> {
        let shown: Vec<_> = (self.mirrored.iter())
            .filter(|sprite| sprite.shows_in(view))
            .collect();
        if shown.is_empty() {
            return Ok(None);
        }
        let eye = Vec3::from(view.eye());
        let facing = ParticleVelocityBasis {
            axes: ParticleVelocityBasis::camera_axes(view)?,
            align: ParticleAlign::Camera,
            velocity: [0.; 3],
            stretch: 0.,
        };
        let mut vertices = Vec::with_capacity(shown.len() * 6);
        let mut batches = Vec::new();
        for sprite in shown {
            let basis = (sprite.velocity_basis.as_ref())
                .map(|basis| basis.seen_by(view))
                .transpose()?;
            let first = u32::try_from(vertices.len())?;
            vertices.extend(sprite.vertices(Some(view), basis.as_ref(), &facing, eye));
            let end = u32::try_from(vertices.len())?;
            let state = (sprite.blend, sprite.batch_id);
            append_batch(&mut batches, sprite.key, state, first..end);
        }
        Ok(Some(ReflectedParticles {
            particles: self,
            vertices: device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some("Reflected particle vertices"),
                contents: bytemuck::cast_slice(&vertices),
                usage: BufferUsages::VERTEX,
            }),
            batches,
        }))
    }

    pub(in crate::preview::gpu) fn draw_masks(
        &self,
        pass: &mut RenderPass<'_>,
        pipeline: &RenderPipeline,
        mut register: impl FnMut(u64) -> Result<Range<u32>>,
    ) -> Result<()> {
        if self.masks.is_empty() {
            return Ok(());
        }
        pass.set_pipeline(pipeline);
        pass.set_vertex_buffer(
            0,
            self.vertices
                .as_ref()
                .context("missing particle masks")?
                .slice(..),
        );
        for (key, (owner, _), range) in &self.masks {
            pass.set_bind_group(1, &self.images[key], &[]);
            pass.draw(range.clone(), register(*owner)?);
        }
        Ok(())
    }

    /// Whether a sprite in view needs a copy of the scene behind it.
    pub(super) fn refracts(&self) -> bool {
        !self.fluids.is_empty()
    }

    /// `pipelines` replace its own in a pass with several samples.
    pub(super) fn draw(
        &self,
        pass: &mut RenderPass<'_>,
        pipelines: Option<&Pipelines>,
        fluid: Option<&fluid::View<'_>>,
    ) -> Result<()> {
        if self.batches.is_empty() {
            return Ok(());
        }
        let vertices = self.vertices.as_ref().expect("prepared vertices");
        self.draw_sprites(pass, pipelines, fluid, (vertices, &self.batches))
    }

    fn draw_sprites(
        &self,
        pass: &mut RenderPass<'_>,
        pipelines: Option<&Pipelines>,
        fluid: Option<&fluid::View<'_>>,
        (vertices, batches): (&Buffer, &[Batch<ParticleBlend>]),
    ) -> Result<()> {
        let pipelines = pipelines.unwrap_or(&self.pipelines);
        pass.push_debug_group("Swarm particles");
        pass.set_vertex_buffer(0, vertices.slice(..));
        let mut row = 0;
        for (key, (blend, _), range) in batches {
            pass.set_pipeline(match blend {
                ParticleBlend::Alpha => &pipelines.alpha.visible,
                ParticleBlend::AlphaBehind => &pipelines.alpha.behind,
                ParticleBlend::AlphaOnTop => &pipelines.alpha.on_top,
                ParticleBlend::Additive => &pipelines.additive.visible,
                ParticleBlend::AdditiveBehind => &pipelines.additive.behind,
                ParticleBlend::AdditiveOnTop => &pipelines.additive.on_top,
                ParticleBlend::Subtractive => &pipelines.subtractive,
                ParticleBlend::Clipped(_) => &pipelines.clipped,
                ParticleBlend::Cutout => &pipelines.cutout,
                ParticleBlend::Fluid(material) => {
                    let view = fluid.context("missing scene behind a sprite")?;
                    view.bind(pass, &self.fluids, (*key, material.normal))?;
                    pass.draw(range.clone(), row..row + 1);
                    row += 1;
                    continue;
                }
            });
            pass.set_bind_group(0, &self.images[key], &[]);
            pass.draw(range.clone(), 0..1);
        }
        pass.pop_debug_group();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sprite_batches_require_the_same_discriminator_and_draw_state() {
        let mut batches = Vec::new();
        let texture = (0, 0, 7);
        for (i, state) in [(false, 2), (false, 2), (false, 3), (true, 3), (false, 2)]
            .into_iter()
            .enumerate()
        {
            let start = i as u32 * 6;
            append_batch(&mut batches, texture, state, start..start + 6);
        }
        assert_eq!(batches.len(), 4);
        assert_eq!(batches[0], (texture, (false, 2), 0..12));
        assert_eq!(batches[1], (texture, (false, 3), 12..18));
        assert_eq!(batches[2], (texture, (true, 3), 18..24));
        assert_eq!(batches[3], (texture, (false, 2), 24..30));
    }

    #[test]
    fn particle_camera_axes_do_not_rotate_with_projection_offset() -> Result<()> {
        let view = CameraView::look_at([2., 4., 3.], [5., 1., -7.], 1.8, [0.2, 80.])?;
        let axes = ParticleVelocityBasis::camera_axes(&view)?;
        let shifted = view.with_projection_offset([0.08, -0.07])?;
        assert_eq!(ParticleVelocityBasis::camera_axes(&shifted)?, axes);
        Ok(())
    }

    #[test]
    fn a_mirror_turns_the_axes_that_follow_the_camera() -> Result<()> {
        let camera = CameraView::look_at([3., 2., 4.], [0.; 3], 1., [0.1, 50.])?;
        let glass = super::super::MirrorGlass {
            center: Vec3::ZERO,
            normal: Vec3::Z,
            radius: 2.,
        };
        let view = super::super::mirror_view(&camera, &[glass], 15.).context("no view")?;
        let basis = |align, axes| ParticleVelocityBasis {
            axes,
            align,
            velocity: [1., 2., 3.],
            stretch: 0.5,
        };
        let axes = ParticleVelocityBasis::camera_axes(&camera)?;
        let fixed = basis(ParticleAlign::Fixed, axes).seen_by(&view)?;
        assert_eq!((fixed.axes, fixed.velocity), (axes, [1., 2., 3.]));
        let turned = basis(ParticleAlign::Camera, axes).seen_by(&view)?;
        assert_eq!(turned.axes, ParticleVelocityBasis::camera_axes(&view)?);
        assert_ne!(turned.axes, axes);
        // The post stays upright and faces the reflected eye.
        let forward = Vec3::from(camera.direction());
        let post = ParticleVelocityBasis::upright_axes(Vec3::Y, forward);
        let [side, up] = basis(ParticleAlign::Upright, post).seen_by(&view)?.axes;
        assert_eq!(up, [0., 1., 0.]);
        assert!(Vec3::from(side).dot(view.direction().into()).abs() < 1e-5);
        assert!(Vec3::from(side).dot(forward).abs() > 0.1);
        Ok(())
    }

    #[test]
    fn ribbon_uv_runs_along_the_path_and_preserves_both_edge_colors() {
        let camera = ParticleVelocityBasis {
            align: ParticleAlign::Fixed,
            axes: [[0.; 3]; 2],
            velocity: [0.; 3],
            stretch: 0.,
        };
        let ribbon = [
            ([0., -1., 0.], [1.; 4]),
            ([0., 1., 0.], [1.; 4]),
            ([2., -0.5, 0.], [0.25; 4]),
            ([2., 0.5, 0.], [0.25; 4]),
        ];
        let sprite = ParticleSprite {
            reflected: true,
            key: (0, 0, 1),
            batch_id: -1,
            position: [0.; 3],
            size: [0.; 2],
            rotation: 0.,
            color: [0.; 4],
            uv: [0.125, 0., 0.25, 1.],
            velocity_basis: None,
            light: None,
            blend: ParticleBlend::Alpha,
            ribbon: Some(ribbon),
        };
        let vertices = sprite.vertices(None, None, &camera, Vec3::ZERO);
        for (v, index) in vertices.iter().zip([0, 1, 2, 2, 1, 3]) {
            assert_eq!(v.clip[..3], ribbon[index].0);
            assert_eq!(v.color, ribbon[index].1);
            assert_eq!(v.uv[0], if index < 2 { 0.125 } else { 0.25 });
            assert_eq!(v.uv[1], (index % 2) as f32);
        }
    }

    #[test]
    fn a_pick_mask_seen_along_x_keeps_the_depth_of_its_corners() -> Result<()> {
        let view = CameraView::look_at([5., 0., 0.], [0.; 3], 1., [0.1, 10.])?;
        let camera = ParticleVelocityBasis {
            align: ParticleAlign::Fixed,
            axes: ParticleVelocityBasis::camera_axes(&view)?,
            velocity: [0.; 3],
            stretch: 0.,
        };
        let sprite = ParticleSprite {
            reflected: true,
            key: (0, 0, 1),
            batch_id: -1,
            position: [1., 2., 3.],
            size: [2., 2.],
            rotation: 0.,
            color: [1.; 4],
            uv: [0., 0., 1., 1.],
            velocity_basis: None,
            light: None,
            blend: ParticleBlend::Alpha,
            ribbon: None,
        };
        let mut corners = sprite
            .vertices(None, None, &camera, Vec3::ZERO)
            .map(|v| v.clip.map(|n| n.round() as i32))
            .to_vec();
        corners.sort_unstable();
        corners.dedup();
        assert_eq!(
            corners,
            [[1, 1, 2, 1], [1, 1, 4, 1], [1, 3, 2, 1], [1, 3, 4, 1]]
        );
        // The drawn sprite has the one depth of its centre.
        let matrix = Mat4::from_cols_array_2d(&view.matrix);
        let center = matrix * Vec3::from_array(sprite.position).extend(1.);
        for v in sprite.vertices(Some(&view), None, &camera, Vec3::ZERO) {
            assert_eq!(v.clip[2..], [center.z, center.w]);
        }
        Ok(())
    }

    #[test]
    fn a_sprite_seen_aslant_in_a_mirror_lies_between_its_neighbours() -> Result<()> {
        let camera = CameraView::look_at([1.5, 0., 2.], [0.; 3], 1., [0.1, 50.])?;
        let glass = super::super::MirrorGlass {
            center: Vec3::ZERO,
            normal: Vec3::Z,
            radius: 2.,
        };
        let view = super::super::mirror_view(&camera, &[glass], 15.).context("no view")?;
        let eye = Vec3::from(view.eye());
        let center = eye + 5. * Vec3::from(view.direction());
        let facing = ParticleVelocityBasis {
            axes: ParticleVelocityBasis::camera_axes(&view)?,
            align: ParticleAlign::Camera,
            velocity: [0.; 3],
            stretch: 0.,
        };
        let sprite = ParticleSprite {
            reflected: true,
            key: (0, 0, 1),
            batch_id: -1,
            position: center.to_array(),
            size: [1.; 2],
            rotation: 0.,
            color: [1.; 4],
            uv: [0., 0., 1., 1.],
            velocity_basis: None,
            light: None,
            blend: ParticleBlend::Alpha,
            ribbon: None,
        };
        let matrix = Mat4::from_cols_array_2d(&view.matrix);
        let corners = sprite.vertices(None, None, &facing, eye);
        let drawn = sprite.vertices(Some(&view), None, &facing, eye);
        for (corner, drawn) in corners.iter().zip(drawn) {
            let corner = Vec3::from_slice(&corner.clip[..3]);
            // What the same pixel shows a little before and behind the corner.
            let [front, back] = [0.98, 1.02].map(|along| {
                let clip = matrix * (eye + along * (corner - eye)).extend(1.);
                clip.z / clip.w
            });
            let depth = drawn.clip[2] / drawn.clip[3];
            assert!(front < depth && depth < back, "{front} {depth} {back}");
        }
        Ok(())
    }

    #[test]
    fn waterfall_velocity_sets_longitudinal_v_and_preserves_atlas_orientation() {
        let mut basis = ParticleVelocityBasis {
            align: ParticleAlign::Fixed,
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
            align: ParticleAlign::Fixed,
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
