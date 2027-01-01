use anyhow::Result;
use glam::{Mat4, Vec3};
use wgpu::*;

use super::super::samples::SampledDevice;
use super::super::world_terrain::{plan_colors, upload_rgba_texture};
use super::super::{cube_texture_view, upload_cube_texture, upload_srgb_cube_texture};
use super::{resources::uniform, CameraView, SceneRenderer, COLOR, DEPTH};
use crate::preview::{PreparedCube, PreparedTexture, SkyClouds, SkyGradient};

const CUBE_FACES: usize = 6;
// Four by four cells per face, two triangles per cell.
const STOCK_DOME_VERTICES: u32 = CUBE_FACES as u32 * 4 * 4 * 6;
const BODY_VERTICES: u32 = 6;
// Seven bands of 32 cells.
const CLOUD_VERTICES: u32 = 7 * 32 * 6;

/// The pictures of what stands in the sky.
pub struct SkyMaterialSource<'a> {
    /// Which of the stars twinkle where: a cube that goes with the dome.
    pub star_noise: &'a PreparedCube,
    pub star_field: &'a [PreparedTexture],
    /// The moon from the full one on, in linear or encoded color as it is.
    pub moons: [&'a [PreparedTexture]; 8],
    pub moon_normals: &'a [PreparedTexture],
    pub sun_halo: &'a [PreparedTexture],
    pub moon_halo: &'a [PreparedTexture],
    pub clouds: &'a [PreparedTexture],
}

/// The uploaded pictures, one binding for every phase of the moon.
pub(super) struct SkyMaterial([BindGroup; 8]);

#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct CloudParameters {
    numbers: [f32; 4],
    tints: [[f32; 4]; 5],
}

impl CloudParameters {
    fn new(clouds: SkyClouds) -> Self {
        let [u, v] = clouds.offset;
        Self {
            numbers: [u, v, clouds.threshold, clouds.sharpness],
            tints: clouds.tints.map(|[r, g, b]| [r, g, b, 0.]),
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct SkyParameters {
    inverse_view_projection: [[f32; 4]; 4],
    sun_and_bloom: [f32; 4],
    colors: [[f32; 4]; 4],
    yaw_and_clip: [f32; 4],
    view_projection: [[f32; 4]; 4],
    dome_origin: [f32; 4],
    dome_eye: [f32; 4],
    dome_turn: [f32; 4],
    sizes: [f32; 4],
    sun_and_stars: [f32; 4],
    halo_and_moon: [f32; 4],
    clouds: [CloudParameters; 2],
}

/// Which parts of the sky the written parameters show.
#[derive(Clone, Copy)]
pub(super) struct Shown {
    dome: bool,
    stars: bool,
    /// The sun, its halo, the moon and its halo.
    bodies: [bool; 4],
    phase: usize,
    clouds: bool,
    /// The scene collects what blooms.
    bloom: bool,
}

impl SkyParameters {
    /// The sky round `eye`, which the camera may stand beside.
    fn new(camera: &CameraView, gradient: SkyGradient, eye: Vec3, probe_yaw: f32) -> (Self, Shown) {
        let dome = gradient.world_dome();
        let (dome_origin, yaw) = dome.map_or(([0.; 4], probe_yaw), |(origin, yaw)| {
            (Vec3::from_array(origin).extend(1.).to_array(), yaw)
        });
        let (sin, cos) = yaw.sin_cos();
        let clip = gradient.minimum_y().filter(|_| camera.depths[1] <= 4_000.);
        let found = gradient.bodies();
        let bodies = found.unwrap_or_default();
        let [(sin_z, cos_z), (sin_x, cos_x)] = bodies.turn.map(f32::sin_cos);
        let color = |color: [f32; 3], w| Vec3::from_array(color).extend(w).to_array();
        let bloom = camera.bloom_high_resolution().is_some();
        let parameters = Self {
            inverse_view_projection: Mat4::from_cols_array_2d(&camera.matrix)
                .inverse()
                .to_cols_array_2d(),
            sun_and_bloom: color(
                gradient.toward_sun(),
                if bloom { gradient.bloom_weight() } else { 1. },
            ),
            colors: gradient.colors().map(|channels| color(channels, 0.)),
            yaw_and_clip: [
                sin,
                cos,
                clip.unwrap_or(0.),
                u8::from(clip.is_some()) as f32,
            ],
            view_projection: camera.matrix,
            dome_origin,
            dome_eye: eye.extend(0.).to_array(),
            dome_turn: [sin_z, cos_z, sin_x, cos_x],
            sizes: bodies.sizes,
            sun_and_stars: color(bodies.sun, bodies.stars),
            halo_and_moon: color(bodies.halo, bodies.moon),
            clouds: bodies.clouds.unwrap_or_default().map(CloudParameters::new),
        };
        let shown = Shown {
            dome: dome.is_some(),
            stars: bodies.stars > 0.,
            bodies: bodies.sizes.map(|size| size > 0.),
            phase: usize::from(bodies.phase),
            clouds: bodies.clouds.is_some(),
            bloom,
        };
        (parameters, shown)
    }

    fn buffer(device: &Device) -> Buffer {
        uniform(
            device,
            "Lot sky parameters",
            std::mem::size_of::<Self>() as u64,
        )
    }
}

/// The sky of the scene, and the pipelines its reflection shares.
pub(super) struct SkyPass {
    layouts: Layouts,
    /// The dome without and with stars, for the scene and for its reflection.
    dome: [[RenderPipeline; 2]; 2],
    sun: RenderPipeline,
    sun_halo: RenderPipeline,
    moon: RenderPipeline,
    moon_halo: RenderPipeline,
    clouds: RenderPipeline,
    cloud_shade: RenderPipeline,
    parameters: Buffer,
    bind_group: BindGroup,
}

struct Layouts {
    frame: BindGroupLayout,
    reflection: BindGroupLayout,
    material: BindGroupLayout,
}

impl Layouts {
    fn new(device: &Device) -> Self {
        let layout = |label, visibility, types: &[BindingType]| {
            let entries: Vec<_> = (0..)
                .zip(types)
                .map(|(binding, &ty)| BindGroupLayoutEntry {
                    binding,
                    visibility,
                    ty,
                    count: None,
                })
                .collect();
            device.create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some(label),
                entries: &entries,
            })
        };
        let texture = |view_dimension| BindingType::Texture {
            sample_type: TextureSampleType::Float { filterable: true },
            view_dimension,
            multisampled: false,
        };
        let [flat, cube] = [TextureViewDimension::D2, TextureViewDimension::Cube].map(texture);
        let sampler = BindingType::Sampler(SamplerBindingType::Filtering);
        let parameters = BindingType::Buffer {
            ty: BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: BufferSize::new(size_of::<SkyParameters>() as u64),
        };
        Self {
            frame: layout(
                "Sky parameters layout",
                ShaderStages::VERTEX_FRAGMENT,
                &[parameters],
            ),
            reflection: layout(
                "Sky reflection layout",
                ShaderStages::FRAGMENT,
                &[cube, sampler],
            ),
            material: layout(
                "Sky material layout",
                ShaderStages::FRAGMENT,
                &[
                    cube, flat, flat, flat, flat, flat, flat, sampler, sampler, sampler,
                ],
            ),
        }
    }

    fn frame(&self, device: &Device, parameters: &Buffer) -> BindGroup {
        bind(
            device,
            "Lot sky",
            &self.frame,
            [parameters.as_entire_binding()],
        )
    }
}

fn bind<'a>(
    device: &Device,
    label: &str,
    layout: &BindGroupLayout,
    resources: impl IntoIterator<Item = BindingResource<'a>>,
) -> BindGroup {
    let entries: Vec<_> = (0..)
        .zip(resources)
        .map(|(binding, resource)| BindGroupEntry { binding, resource })
        .collect();
    device.create_bind_group(&BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &entries,
    })
}

fn sampler(device: &Device, address: AddressMode, mipmap_filter: MipmapFilterMode) -> Sampler {
    device.create_sampler(&SamplerDescriptor {
        label: Some("Sky sampler"),
        address_mode_u: address,
        address_mode_v: address,
        address_mode_w: address,
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        mipmap_filter,
        ..Default::default()
    })
}

impl SkyMaterial {
    fn new(
        (device, queue): (&Device, &Queue),
        sky: &SkyPass,
        source: &SkyMaterialSource<'_>,
    ) -> Result<Self> {
        let flat = |mips: &[PreparedTexture], format| {
            let plan = plan_colors(&device.limits(), std::iter::once(mips), false)?;
            let mips = std::iter::once(mips);
            let texture = upload_rgba_texture(device, queue, &plan, mips, "Sky", format);
            anyhow::Ok(texture.create_view(&TextureViewDescriptor {
                dimension: Some(TextureViewDimension::D2),
                ..Default::default()
            }))
        };
        // These are read without their smaller levels.
        let sharp =
            |mips: &[PreparedTexture]| flat(&mips[..mips.len().min(1)], TextureFormat::Rgba8Unorm);
        let noise = cube_texture_view(&upload_cube_texture(device, queue, source.star_noise)?);
        let field = flat(source.star_field, TextureFormat::Rgba8Unorm)?;
        let normals = sharp(source.moon_normals)?;
        let [sun_halo, moon_halo] = [sharp(source.sun_halo)?, sharp(source.moon_halo)?];
        let clouds = sharp(source.clouds)?;
        let clamped = sampler(device, AddressMode::ClampToEdge, MipmapFilterMode::Nearest);
        let repeated = sampler(device, AddressMode::Repeat, MipmapFilterMode::Nearest);
        let smooth = sampler(device, AddressMode::ClampToEdge, MipmapFilterMode::Linear);
        let mut moons = Vec::with_capacity(8);
        for mips in source.moons {
            moons.push(flat(mips, TextureFormat::Rgba8UnormSrgb)?);
        }
        let binding = |phase: usize| {
            let views = [
                &noise,
                &field,
                &moons[phase],
                &normals,
                &sun_halo,
                &moon_halo,
                &clouds,
            ];
            let samplers = [&clamped, &repeated, &smooth].map(BindingResource::Sampler);
            let resources = views.map(BindingResource::TextureView);
            bind(
                device,
                "Sky material",
                &sky.layouts.material,
                resources.into_iter().chain(samplers),
            )
        };
        Ok(Self(std::array::from_fn(binding)))
    }
}

impl SceneRenderer {
    /// Whether the sun, the moon, the stars and the clouds have their pictures.
    pub fn has_sky_material(&self) -> bool {
        self.resources.sky_material.get().is_some()
    }

    /// Gives the sky of all scenes its pictures, once.
    pub fn upload_sky_material(
        &self,
        gpu: (&Device, &Queue),
        source: &SkyMaterialSource<'_>,
    ) -> Result<()> {
        let material = SkyMaterial::new(
            gpu,
            self.resources.sky(&SampledDevice::single(gpu.0)),
            source,
        )?;
        self.resources.sky_material.get_or_init(|| material);
        Ok(())
    }
}

impl SkyPass {
    pub fn new(device: &SampledDevice<'_>) -> Self {
        let layouts = Layouts::new(device);
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("Lot sky"),
            source: ShaderSource::Wgsl(
                concat!(
                    include_str!("sky.wgsl"),
                    "\n",
                    include_str!("sky_bodies.wgsl")
                )
                .into(),
            ),
        });
        let pipeline = |vertex, fragment, blend, write_mask| {
            sky_pipeline(
                device,
                &layouts,
                &shader,
                (vertex, fragment),
                (blend, write_mask),
            )
        };
        let dome = |fragment| pipeline("sky_vertex", fragment, None, ColorWrites::ALL);
        let added = |src_factor| {
            let component = BlendComponent {
                src_factor,
                dst_factor: BlendFactor::One,
                operation: BlendOperation::Add,
            };
            Some(BlendState {
                color: component,
                alpha: component,
            })
        };
        let all = ColorWrites::ALL;
        let over = Some(BlendState::ALPHA_BLENDING);
        let parameters = SkyParameters::buffer(device);
        Self {
            dome: [
                [dome("sky_color"), dome("starry_sky_color")],
                [dome("reflect_sky_color"), dome("reflect_starry_sky_color")],
            ],
            sun: pipeline("sun_vertex", "sun_color", added(BlendFactor::One), all),
            sun_halo: pipeline(
                "sun_halo_vertex",
                "sun_halo_color",
                added(BlendFactor::SrcAlpha),
                all,
            ),
            moon: pipeline("moon_vertex", "moon_color", over, ColorWrites::COLOR),
            moon_halo: pipeline(
                "moon_halo_vertex",
                "moon_halo_color",
                added(BlendFactor::SrcAlpha),
                all,
            ),
            clouds: pipeline("cloud_vertex", "cloud_color", over, ColorWrites::COLOR),
            cloud_shade: pipeline("cloud_vertex", "cloud_shade", None, ColorWrites::ALPHA),
            bind_group: layouts.frame(device, &parameters),
            parameters,
            layouts,
        }
    }

    pub fn write(&self, queue: &Queue, camera: &CameraView, gradient: SkyGradient) -> Shown {
        let eye = Vec3::from_array(camera.eye());
        let (params, shown) = SkyParameters::new(camera, gradient, eye, 0.);
        queue.write_buffer(&self.parameters, 0, bytemuck::bytes_of(&params));
        shown
    }

    pub fn draw(&self, pass: &mut RenderPass<'_>, material: Option<&SkyMaterial>, shown: Shown) {
        self.draw_view(pass, (&self.bind_group, None), material, shown);
    }

    /// Draws the dome and then what stands before it, from back to front.
    fn draw_view(
        &self,
        pass: &mut RenderPass<'_>,
        (frame, reflection): (&BindGroup, Option<&BindGroup>),
        material: Option<&SkyMaterial>,
        shown: Shown,
    ) {
        pass.set_bind_group(0, frame, &[]);
        if let Some(reflection) = reflection {
            pass.set_bind_group(1, reflection, &[]);
        }
        let material = material.filter(|_| shown.dome);
        if let Some(material) = material {
            pass.set_bind_group(2, &material.0[shown.phase], &[]);
        }
        let stars = shown.stars && material.is_some();
        let dome = &self.dome[usize::from(reflection.is_some())];
        pass.set_pipeline(&dome[usize::from(stars)]);
        pass.draw(0..if shown.dome { STOCK_DOME_VERTICES } else { 3 }, 0..1);
        if material.is_none() {
            return;
        }
        let [sun, sun_halo, moon, moon_halo] = shown.bodies;
        let bodies = [
            (moon, &self.moon),
            (sun_halo, &self.sun_halo),
            (sun, &self.sun),
            (moon_halo, &self.moon_halo),
        ];
        for (_, pipeline) in bodies.into_iter().filter(|(shown, _)| *shown) {
            pass.set_pipeline(pipeline);
            pass.draw(0..BODY_VERTICES, 0..1);
        }
        if shown.clouds {
            pass.set_pipeline(&self.clouds);
            pass.draw(0..CLOUD_VERTICES, 0..1);
            if shown.bloom {
                pass.set_pipeline(&self.cloud_shade);
                pass.draw(0..CLOUD_VERTICES, 0..1);
            }
        }
    }
}

pub(super) struct SkyReflectionPass {
    cube: BindGroup,
    faces: [(Buffer, BindGroup); CUBE_FACES],
}

impl SkyReflectionPass {
    pub const PARAMETER_BYTES: u64 = (std::mem::size_of::<SkyParameters>() * CUBE_FACES) as u64;

    pub fn new(
        (device, queue): (&Device, &Queue),
        sky: &SkyPass,
        cube: &PreparedCube,
    ) -> Result<Self> {
        let view = cube_texture_view(&upload_srgb_cube_texture(device, queue, cube)?);
        let sampler = sampler(device, AddressMode::ClampToEdge, MipmapFilterMode::Nearest);
        let cube = bind(
            device,
            "Reflection sky",
            &sky.layouts.reflection,
            [
                BindingResource::TextureView(&view),
                BindingResource::Sampler(&sampler),
            ],
        );
        // Queue writes for all six faces precede the same submission.
        let faces = std::array::from_fn(|_| {
            let parameters = SkyParameters::buffer(device);
            let bind_group = sky.layouts.frame(device, &parameters);
            (parameters, bind_group)
        });
        Ok(Self { cube, faces })
    }

    /// `eye` is the camera of the scene that the sky stands round.
    pub fn write_face(
        &self,
        queue: &Queue,
        index: usize,
        camera: &CameraView,
        (gradient, eye, probe_yaw): (SkyGradient, Vec3, f32),
    ) -> Shown {
        let (params, shown) = SkyParameters::new(camera, gradient, eye, probe_yaw);
        queue.write_buffer(&self.faces[index].0, 0, bytemuck::bytes_of(&params));
        shown
    }

    pub fn draw_face(
        &self,
        pass: &mut RenderPass<'_>,
        index: usize,
        (sky, material): (&SkyPass, Option<&SkyMaterial>),
        shown: Shown,
    ) {
        let groups = (&self.faces[index].1, Some(&self.cube));
        sky.draw_view(pass, groups, material, shown);
    }
}

fn sky_pipeline(
    device: &SampledDevice<'_>,
    layouts: &Layouts,
    shader: &ShaderModule,
    (vertex, fragment): (&str, &str),
    (blend, write_mask): (Option<BlendState>, ColorWrites),
) -> RenderPipeline {
    let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
        label: Some("Sky layout"),
        bind_group_layouts: &[
            Some(&layouts.frame),
            fragment
                .starts_with("reflect")
                .then_some(&layouts.reflection),
            (!matches!(fragment, "sky_color" | "reflect_sky_color")).then_some(&layouts.material),
        ],
        immediate_size: 0,
    });
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some(fragment),
        layout: Some(&layout),
        vertex: VertexState {
            module: shader,
            entry_point: Some(vertex),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: PrimitiveState::default(),
        depth_stencil: Some(DepthStencilState {
            format: DEPTH,
            depth_write_enabled: Some(false),
            depth_compare: Some(CompareFunction::Always),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: MultisampleState::default(),
        fragment: Some(FragmentState {
            module: shader,
            entry_point: Some(fragment),
            compilation_options: Default::default(),
            targets: &[Some(ColorTargetState {
                format: COLOR,
                blend,
                write_mask,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}
