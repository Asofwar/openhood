use std::{
    borrow::Cow,
    sync::{Mutex, OnceLock, PoisonError},
};

use super::super::{particle_jet, precipitation, samples::SampledDevice, sea};
use super::gamma::GammaBlit;
use super::occults::{OccultSurface, SURFACES};
use super::plants::PlantPipelines;
use super::probe::SceneProbe;
use super::sky::{SkyMaterial, SkyPass};
use super::{
    fullbright_vertex_layouts, lightmap_vertex_layouts, vertex_entry, vertex_layouts,
    PreviewRenderer, CASCADES, COLOR, DEPTH, SHADOW_FORMAT,
};
use crate::preview::gpu::{cube_texture_view, OverlayPipelines};
use wgpu::*;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct LightParameters {
    pub projections: [[[f32; 4]; 4]; CASCADES],
    pub camera_depth: [f32; 4],
    pub toward_light: [f32; 4],
    pub splits: [f32; 4],
    pub blend_starts: [f32; 4],
    pub camera_eye: [f32; 4],
    pub terrain_projection: [[f32; 4]; 4],
    pub terrain_fog_parameters: [f32; 4],
    pub terrain_fog_color: [f32; 4],
    pub terrain_water_parameters: [f32; 4],
    pub terrain_water_color: [f32; 4],
    pub diffuse_probe: [f32; 4],
    pub raw_color: [f32; 4],
    pub sun_color: [f32; 4],
    pub probe_light: [f32; 4],
    pub lot_tint: [f32; 4],
    pub black_light: [[f32; 4]; 2],
}

pub struct ShadowView {
    pub layer: TextureView,
    pub matrix: Buffer,
    pub bind: BindGroup,
}

pub(super) struct TerrainShadowView {
    pub shadow: ShadowView,
    pub lighting: BindGroup,
}

pub(super) struct MaterialPipelines {
    pub regular: RenderPipeline,
    /// The main colour pass draws the solid parts of a Sim without back faces.
    pub sims: Option<SimPipelines>,
    pub billboards: RenderPipeline,
    /// `regular` and `billboards` for the rugs of the main colour pass.
    pub rugs: [Option<RenderPipeline>; 2],
    pub meteor_shadow: Option<RenderPipeline>,
    pub terrain: Option<RenderPipeline>,
    pub baked_terrain_fog: Option<RenderPipeline>,
    /// `regular` with the light map of the world, for the streets.
    pub street: Option<RenderPipeline>,
    /// `billboards` with the light maps of the world.
    pub lit_billboards: Option<RenderPipeline>,
    pub baked_lot: Option<RenderPipeline>,
    pub depth_only: bool,
}

/// A rug has the height of its floor, and the game draws it one step of the
/// depth buffer nearer. Here the clip space depths of a wide lot are rounded
/// by up to 1.5e-5, so one step would leave holes. This is about a millimetre
/// for a camera five metres away.
const RUG_NEARER: f64 = 4e-5;

/// Mixes a fading surface with the scene by the opacity in the blend constant.
/// The target alpha stays the bloom mask of the scene behind.
pub(super) const FADED: BlendState = BlendState {
    color: BlendComponent {
        src_factor: BlendFactor::Constant,
        dst_factor: BlendFactor::OneMinusConstant,
        operation: BlendOperation::Add,
    },
    alpha: BlendComponent {
        src_factor: BlendFactor::Zero,
        dst_factor: BlendFactor::One,
        operation: BlendOperation::Add,
    },
};

/// Keeps a caster of a shadow cascade off its own surface.
const CASCADE_BIAS: DepthBiasState = DepthBiasState {
    constant: 2,
    slope_scale: 2.,
    clamp: 0.,
};

/// Leaves the target as it is: a colour program then writes only its depth,
/// with its own alpha test.
pub(super) const DEPTH_ONLY: BlendState = {
    let keep = BlendComponent {
        src_factor: BlendFactor::Zero,
        dst_factor: BlendFactor::One,
        operation: BlendOperation::Add,
    };
    BlendState {
        color: keep,
        alpha: keep,
    }
};

/// Mixes a surface with the scene by its own alpha.
const COVERED: BlendState = BlendState {
    color: BlendComponent {
        src_factor: BlendFactor::SrcAlpha,
        dst_factor: BlendFactor::OneMinusSrcAlpha,
        operation: BlendOperation::Add,
    },
    alpha: FADED.alpha,
};

/// Adds a glow to the scene.
const ADDED: BlendState = BlendState {
    color: BlendComponent {
        src_factor: BlendFactor::One,
        dst_factor: BlendFactor::One,
        operation: BlendOperation::Add,
    },
    alpha: FADED.alpha,
};

/// How a pipeline treats what is already in the target.
pub(super) struct Mixing {
    blend: Option<BlendState>,
    stencil: StencilState,
    /// The faces it leaves out.
    cull: Option<Face>,
    writes_depth: bool,
    /// See `nearer` of the shader.
    nearer: f64,
}

impl Mixing {
    /// Replaces the target where it is nearer, like a pipeline without mixing.
    fn solid() -> Self {
        Self {
            blend: None,
            stencil: StencilState::default(),
            cull: None,
            writes_depth: true,
            nearer: 0.,
        }
    }
}

impl From<BlendState> for Mixing {
    fn from(blend: BlendState) -> Self {
        Self {
            blend: Some(blend),
            ..Self::solid()
        }
    }
}

/// Lets the draws of a model colour a pixel only once. The two sides of
/// some hair lie exactly on each other, so an equal depth does not tell them
/// apart. Every model needs a stencil reference of its own.
fn once_per_pixel() -> StencilState {
    let face = StencilFaceState {
        compare: CompareFunction::NotEqual,
        fail_op: StencilOperation::Keep,
        depth_fail_op: StencilOperation::Keep,
        pass_op: StencilOperation::Replace,
    };
    StencilState {
        front: face,
        back: face,
        read_mask: 0xff,
        write_mask: 0xff,
    }
}

/// The skin and clothes of a Sim, and the hair, which has soft edges.
pub(super) struct SimPipelines {
    pub body: RenderPipeline,
    pub two_sided: RenderPipeline,
    pub hair: RenderPipeline,
    /// By [`OccultSurface`], once the lot has such a Sim.
    pub occult: OnceLock<[RenderPipeline; 3]>,
}

/// The two draws of a fading Sim. The first leaves only its nearest surface.
pub(super) struct FadedSim {
    pub depth: SimPipelines,
    pub color: SimPipelines,
}

/// The draws of a fading model. The first leaves only its nearest surface
/// for the others, so its body does not show through its clothes. Of two sides
/// in one place the front gives the colour.
pub(super) struct FadedModel {
    pub depth: RenderPipeline,
    pub front: RenderPipeline,
    pub back: RenderPipeline,
}

/// Sets the opacity that [`FADED`] pipelines use.
pub(super) fn set_opacity(pass: &mut RenderPass<'_>, opacity: f32) {
    let value = f64::from(opacity);
    pass.set_blend_constant(Color {
        r: value,
        g: value,
        b: value,
        a: value,
    });
}

pub(super) struct TerrainBloomPipelines {
    pub painted: RenderPipeline,
    pub baked: RenderPipeline,
}

pub(super) struct Resources {
    pub color: MaterialPipelines,
    pub burnt: RenderPipeline,
    pub sea: RenderPipeline,
    pub lot_water: RenderPipeline,
    pub jets: [RenderPipeline; 2],
    pub particle_models: RenderPipeline,
    pub fullbright: RenderPipeline,
    pub interior: RenderPipeline,
    pub emission: RenderPipeline,
    /// Fading billboards, then those with the light maps of the world.
    pub faded_billboards: [RenderPipeline; 2],
    pub faded_model: FadedModel,
    pub plants: PlantPipelines,
    pub faded_sim: FadedSim,
    pub hair_edges: RenderPipeline,
    pub overlays: OverlayPipelines,
    pub terrain_bloom: TerrainBloomPipelines,
    pub probe_color: MaterialPipelines,
    pub depth: MaterialPipelines,
    pub terrain_depth: MaterialPipelines,
    pub shadow_views: [ShadowView; CASCADES],
    shader: ShaderModule,
    pub lighting_buffer: Buffer,
    pub lighting: BindGroup,
    pub gamma_blit: Mutex<Option<GammaBlit>>,
    /// Held only while it rains.
    pub precipitation: Mutex<Option<precipitation::Precipitation>>,
    /// Built with the renderer: at the first drop they would hold up a frame.
    pub rain_pipelines: precipitation::Pipelines,
    view_layout: BindGroupLayout,
    lighting_bindings: LightingBindings,
    terrain_shadows: [OnceLock<TerrainShadowView>; 2],
    diffuse_lighting: Mutex<Option<DiffuseLighting>>,
    sky: OnceLock<SkyPass>,
    pub sky_material: OnceLock<SkyMaterial>,
}

struct DiffuseLighting {
    diffuse: Option<TextureView>,
    specular: Option<TextureView>,
    room: Option<TextureView>,
    terrain: TextureView,
    bind: BindGroup,
}

impl Resources {
    pub fn new(device: &SampledDevice<'_>, preview: &PreviewRenderer, resolution: u32) -> Self {
        let atlas = shadow_texture(device, "Lot shadow depth maps", resolution, CASCADES as u32);
        let lighting_bindings = LightingBindings::new(device, &atlas);
        let lighting_buffer = uniform(
            device,
            "Lot lighting parameters",
            std::mem::size_of::<LightParameters>() as u64,
        );
        let view_layout = preview.filled.get_bind_group_layout(0);
        let shadow_views = std::array::from_fn(|index| {
            let layer = atlas.create_view(&TextureViewDescriptor {
                dimension: Some(TextureViewDimension::D2),
                base_array_layer: index as u32,
                array_layer_count: Some(1),
                ..Default::default()
            });
            shadow_view(device, &view_layout, layer)
        });
        let lighting =
            lighting_bindings.bind(device, &lighting_buffer, &shadow_views[0].layer, [None; 3]);
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("Lot lighting and shadow shaders"),
            source: ShaderSource::Wgsl(
                concat!(
                    include_str!("../../preview.wgsl"),
                    "\n",
                    include_str!("../scene.wgsl"),
                    "\n",
                    include_str!("../eyes.wgsl"),
                    "\n",
                    include_str!("occults.wgsl"),
                    "\n",
                    include_str!("../sea.wgsl"),
                    "\n",
                    include_str!("../particle_jet.wgsl"),
                    "\n",
                    include_str!("../precipitation.wgsl"),
                    "\n",
                    include_str!("particle_models.wgsl"),
                    "\n",
                    include_str!("burnt.wgsl"),
                    "\n",
                    include_str!("plants.wgsl")
                )
                .into(),
            ),
        });
        let color_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("Lot color pipeline layout"),
            bind_group_layouts: &[
                Some(&view_layout),
                Some(&preview.material_layout),
                Some(&lighting_bindings.layout),
            ],
            immediate_size: 0,
        });
        let terrain_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("Lot terrain color pipeline layout"),
            bind_group_layouts: &[
                Some(&view_layout),
                Some(&preview.material_layout),
                Some(&lighting_bindings.layout),
                Some(&preview.terrain_paint_layout),
            ],
            immediate_size: 0,
        });
        let depth_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("Lot shadow pipeline layout"),
            bind_group_layouts: &[Some(&view_layout), Some(&preview.material_layout)],
            immediate_size: 0,
        });
        let jets = particle_jet::pipelines(device, &shader, preview, &lighting_bindings.layout);
        let [sea, lot_water] = [
            ["sea_vertex", "shaded_sea"],
            ["lot_water_vertex", "shaded_lot_water"],
        ]
        .map(|entries| {
            sea::pipeline(
                device,
                &shader,
                &view_layout,
                &preview.sea_layout,
                &lighting_bindings.layout,
                entries,
            )
        });
        // The walls of these models have no thickness: both sides lie in one
        // plane, and only culling tells them apart.
        let baked_lot = |cull| {
            scene_pipeline(
                device,
                &color_layout,
                &shader,
                ("shaded_baked_lot", "terrain_fog_vertex"),
                None,
                &vertex_layouts(false),
                Some(Mixing {
                    cull: Some(cull),
                    ..Mixing::solid()
                }),
            )
        };
        let sim_pipeline = |entry, cull, blend, stencil, writes_depth| {
            let mixing = Mixing {
                blend,
                stencil,
                cull,
                writes_depth,
                ..Mixing::solid()
            };
            scene_pipeline(
                device,
                &color_layout,
                &shader,
                (entry, vertex_entry(false)),
                None,
                &vertex_layouts(false),
                Some(mixing),
            )
        };
        let back = Some(Face::Back);
        let sims = |blend: Option<BlendState>, stencil: StencilState| SimPipelines {
            body: sim_pipeline("shaded_scene", back, blend, stencil.clone(), true),
            two_sided: sim_pipeline("shaded_scene", None, blend, stencil.clone(), true),
            hair: sim_pipeline("shaded_hair", back, blend, stencil, true),
            occult: OnceLock::new(),
        };
        let no_stencil = StencilState::default;
        let faded_sim = FadedSim {
            depth: sims(Some(DEPTH_ONLY), no_stencil()),
            color: sims(Some(FADED), once_per_pixel()),
        };
        let hair_edges = sim_pipeline("shaded_hair_edge", back, Some(COVERED), no_stencil(), false);
        let overlay = |entry, blend| sim_pipeline(entry, None, Some(blend), no_stencil(), false);
        let overlays = OverlayPipelines {
            alpha: overlay("shaded_overlay", COVERED),
            glass: overlay("shaded_glass", COVERED),
            pane: sim_pipeline("shaded_pane", back, Some(ADDED), no_stencil(), false),
            glow: overlay("shaded_glow", ADDED),
        };
        let billboards = |lit, mixing| {
            let (layout, entry) = match lit {
                true => (&terrain_layout, "shaded_billboard"),
                false => (&color_layout, "shaded_scene"),
            };
            scene_pipeline(
                device,
                layout,
                &shader,
                (entry, vertex_entry(true)),
                None,
                &vertex_layouts(true),
                mixing,
            )
        };
        let color = MaterialPipelines {
            lit_billboards: Some(billboards(true, None)),
            sims: Some(sims(None, no_stencil())),
            rugs: [false, true].map(|billboards| {
                Some(scene_pipeline(
                    device,
                    &color_layout,
                    &shader,
                    ("shaded_scene", vertex_entry(billboards)),
                    None,
                    &vertex_layouts(billboards),
                    Some(Mixing {
                        nearer: RUG_NEARER,
                        ..Mixing::solid()
                    }),
                ))
            }),
            baked_lot: Some(baked_lot(Face::Back)),
            baked_terrain_fog: Some(scene_pipeline(
                device,
                &color_layout,
                &shader,
                ("shaded_baked_terrain_fog", "terrain_fog_vertex"),
                None,
                &vertex_layouts(false),
                None,
            )),
            street: Some(scene_pipeline(
                device,
                &terrain_layout,
                &shader,
                ("shaded_street", vertex_entry(false)),
                None,
                &vertex_layouts(false),
                None,
            )),
            ..scene_pipelines(
                device,
                &color_layout,
                &shader,
                "shaded_scene",
                None,
                Some((&terrain_layout, "shaded_terrain_scene")),
            )
        };
        let fullbright = scene_pipeline(
            device,
            &color_layout,
            &shader,
            ("shaded_fullbright", "fullbright_vertex"),
            None,
            &fullbright_vertex_layouts(),
            None,
        );
        let interior = scene_pipeline(
            device,
            &color_layout,
            &shader,
            ("shaded_interior", "interior_vertex"),
            None,
            &lightmap_vertex_layouts(),
            None,
        );
        let emission = scene_pipeline(
            device,
            &color_layout,
            &shader,
            ("shaded_emission", "emission_vertex"),
            None,
            &lightmap_vertex_layouts(),
            None,
        );
        let faded_billboards = [false, true].map(|lit| billboards(lit, Some(FADED.into())));
        // One program in both draws keeps the depths and the alpha test equal.
        let faded_model = |mixing| {
            scene_pipeline(
                device,
                &color_layout,
                &shader,
                ("shaded_scene", vertex_entry(false)),
                None,
                &vertex_layouts(false),
                Some(mixing),
            )
        };
        let faded_side = |hidden| {
            faded_model(Mixing {
                blend: Some(FADED),
                stencil: once_per_pixel(),
                cull: Some(hidden),
                ..Mixing::solid()
            })
        };
        let faded_model = FadedModel {
            depth: faded_model(DEPTH_ONLY.into()),
            front: faded_side(Face::Back),
            back: faded_side(Face::Front),
        };
        let blend_terrain_bloom = BlendState {
            color: BlendComponent::REPLACE,
            alpha: BlendComponent {
                src_factor: BlendFactor::Zero,
                dst_factor: BlendFactor::SrcAlpha,
                operation: BlendOperation::Add,
            },
        };
        let terrain_bloom = TerrainBloomPipelines {
            painted: scene_pipeline(
                device,
                &terrain_layout,
                &shader,
                ("shaded_terrain_scene", "terrain_vertex"),
                None,
                &vertex_layouts(false),
                Some(blend_terrain_bloom.into()),
            ),
            baked: scene_pipeline(
                device,
                &color_layout,
                &shader,
                ("shaded_baked_terrain_fog", "terrain_fog_vertex"),
                None,
                &vertex_layouts(false),
                Some(blend_terrain_bloom.into()),
            ),
        };
        let probe_color = MaterialPipelines {
            // The left-handed cameras of the cube turn the winding around.
            baked_lot: Some(baked_lot(Face::Front)),
            ..scene_pipelines(
                device,
                &color_layout,
                &shader,
                "shaded_probe",
                None,
                Some((&terrain_layout, "shaded_terrain_probe")),
            )
        };
        let mut depth = scene_pipelines(
            device,
            &depth_layout,
            &shader,
            "shadow_caster",
            Some(CASCADE_BIAS),
            None,
        );
        let mut terrain_depth = scene_pipelines(
            device,
            &depth_layout,
            &shader,
            "shadow_caster",
            Some(DepthBiasState {
                constant: 0,
                slope_scale: 1.,
                clamp: 0.,
            }),
            None,
        );
        let meteor = meteor_pipeline(device, &view_layout, &shader);
        let rain_pipelines = precipitation::Pipelines::new(
            device,
            &shader,
            preview,
            [&lighting_bindings.layout, &view_layout],
        );
        depth.meteor_shadow = Some(meteor.clone());
        terrain_depth.meteor_shadow = Some(meteor);
        Self {
            color,
            burnt: super::burnt::pipeline(device, &shader, &view_layout, &lighting_bindings.layout),
            sea,
            lot_water,
            jets,
            particle_models: scene_pipeline(
                device,
                &color_layout,
                &shader,
                ("swarm_model_color", "swarm_model_vertex"),
                None,
                &super::particles::models::layouts(),
                None,
            ),
            fullbright,
            interior,
            emission,
            faded_billboards,
            faded_model,
            plants: PlantPipelines::new(
                device,
                &shader,
                &color_layout,
                (&depth_layout, CASCADE_BIAS),
            ),
            faded_sim,
            hair_edges,
            overlays,
            terrain_bloom,
            probe_color,
            depth,
            terrain_depth,
            shadow_views,
            lighting_buffer,
            lighting,
            gamma_blit: Mutex::new(None),
            precipitation: Mutex::new(None),
            rain_pipelines,
            view_layout,
            lighting_bindings,
            terrain_shadows: std::array::from_fn(|_| OnceLock::new()),
            diffuse_lighting: Mutex::new(None),
            sky: OnceLock::new(),
            sky_material: OnceLock::new(),
            shader,
        }
    }

    /// Makes the pipelines of occult Sims for the first of them.
    pub fn prepare_occults(&self, device: &SampledDevice<'_>, preview: &PreviewRenderer) {
        let make = |blend: Option<BlendState>, stencil: StencilState| {
            SURFACES.map(|surface| {
                let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
                    label: Some("Occult Sim layout"),
                    bind_group_layouts: &[
                        Some(&self.view_layout),
                        Some(&preview.material_layout),
                        Some(&self.lighting_bindings.layout),
                        (surface == OccultSurface::Skin).then_some(&preview.garment_layout),
                    ],
                    immediate_size: 0,
                });
                scene_pipeline(
                    device,
                    &layout,
                    &self.shader,
                    surface.entries(),
                    None,
                    &surface.vertex_layouts(),
                    Some(Mixing {
                        blend,
                        stencil: stencil.clone(),
                        cull: Some(Face::Back),
                        ..Mixing::solid()
                    }),
                )
            })
        };
        if let Some(sims) = &self.color.sims {
            sims.occult
                .get_or_init(|| make(None, StencilState::default()));
        }
        (self.faded_sim.color.occult).get_or_init(|| make(Some(FADED), once_per_pixel()));
    }

    pub fn precipitation(
        &self,
        device: &Device,
        rain: &precipitation::PrecipitationDraw<'_>,
    ) -> precipitation::Precipitation {
        let size = precipitation::cover_texels();
        let texture = shadow_texture(device, "Rain cover depth map", size, 1);
        let layer = texture.create_view(&TextureViewDescriptor::default());
        let cover = shadow_view(device, &self.view_layout, layer);
        precipitation::Precipitation::new(device, cover, rain)
    }

    pub fn sky(&self, device: &SampledDevice<'_>) -> &SkyPass {
        self.sky.get_or_init(|| SkyPass::new(device))
    }

    pub(super) fn set_object_lamps(&self, queue: &Queue, lamps: &[ObjectLamp]) {
        let lamps = &lamps[..lamps.len().min(MAX_OBJECT_LAMPS)];
        let mut written =
            (self.lighting_bindings.written_lamps.lock()).unwrap_or_else(PoisonError::into_inner);
        if !lamps.is_empty() && *written != lamps {
            let bytes = bytemuck::cast_slice(lamps);
            queue.write_buffer(&self.lighting_bindings.object_lamps, 0, bytes);
            *written = lamps.to_vec();
        }
    }

    pub(super) fn lighting_for_scene<'a>(
        &'a self,
        device: &Device,
        terrain: Option<&'a TerrainShadowView>,
        probe: Option<&SceneProbe>,
    ) -> Cow<'a, BindGroup> {
        let mut cache = self
            .diffuse_lighting
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let specular = probe
            .and_then(SceneProbe::captured_cube)
            .map(|cube| &cube.1);
        let diffuse = probe.and_then(SceneProbe::diffuse_cube);
        let room = probe.and_then(SceneProbe::room_cube).map(|cube| &cube.1);
        if diffuse.is_none() && room.is_none() {
            *cache = None;
            return Cow::Borrowed(terrain.map_or(&self.lighting, |view| &view.lighting));
        }
        let terrain = terrain.map_or(&self.shadow_views[0].layer, |view| &view.shadow.layer);
        if let Some(cached) = cache
            .as_ref()
            .filter(|cached| cached.diffuse.as_ref() == diffuse && &cached.terrain == terrain)
            .filter(|cached| cached.specular.as_ref() == specular && cached.room.as_ref() == room)
        {
            return Cow::Owned(cached.bind.clone());
        }
        let bind = self.lighting_bindings.bind(
            device,
            &self.lighting_buffer,
            terrain,
            [diffuse, specular, room],
        );
        *cache = Some(DiffuseLighting {
            diffuse: diffuse.cloned(),
            specular: specular.cloned(),
            room: room.cloned(),
            terrain: terrain.clone(),
            bind: bind.clone(),
        });
        Cow::Owned(bind)
    }

    pub(super) fn terrain_shadow(&self, device: &Device, resolution: u32) -> &TerrainShadowView {
        let slot = match resolution {
            1024 => &self.terrain_shadows[0],
            2048 => &self.terrain_shadows[1],
            _ => unreachable!("terrain shadow resolution was validated by the caller"),
        };
        slot.get_or_init(|| {
            let texture = shadow_texture(device, "Terrain shadow depth map", resolution, 1);
            let layer = texture.create_view(&TextureViewDescriptor::default());
            let shadow = shadow_view(device, &self.view_layout, layer);
            let lighting = self.lighting_bindings.bind(
                device,
                &self.lighting_buffer,
                &shadow.layer,
                [None; 3],
            );
            TerrainShadowView { shadow, lighting }
        })
    }
}

struct LightingBindings {
    layout: BindGroupLayout,
    atlas: TextureView,
    cascade_sampler: Sampler,
    terrain_sampler: Sampler,
    black_diffuse: TextureView,
    diffuse_sampler: Sampler,
    object_lamps: Buffer,
    /// The list in the buffer.
    written_lamps: Mutex<Vec<ObjectLamp>>,
}

/// A lamp in the list that instances point into.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ObjectLamp {
    direction: [f32; 4],
    color: [f32; 4],
}

impl ObjectLamp {
    /// `direction` is the unit vector toward the lamp in the frame of the scene.
    pub fn new([x, y, z]: [f32; 3], [r, g, b]: [f32; 3]) -> Self {
        Self {
            direction: [x, y, z, 0.],
            color: [r, g, b, 0.],
        }
    }
}

/// The length of that list.
pub const MAX_OBJECT_LAMPS: usize = 8192;

impl LightingBindings {
    fn new(device: &Device, atlas: &Texture) -> Self {
        let entry = |binding, visibility, ty| BindGroupLayoutEntry {
            binding,
            visibility,
            count: None,
            ty,
        };
        let depth = |view_dimension| BindingType::Texture {
            sample_type: TextureSampleType::Depth,
            view_dimension,
            multisampled: false,
        };
        let cube = BindingType::Texture {
            sample_type: TextureSampleType::Float { filterable: true },
            view_dimension: TextureViewDimension::Cube,
            multisampled: false,
        };
        let comparison = BindingType::Sampler(SamplerBindingType::Comparison);
        let layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("Lot lighting layout"),
            entries: &[
                entry(
                    0,
                    ShaderStages::VERTEX_FRAGMENT,
                    BindingType::Buffer {
                        ty: BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: BufferSize::new(
                            std::mem::size_of::<LightParameters>() as u64
                        ),
                    },
                ),
                entry(
                    1,
                    ShaderStages::FRAGMENT,
                    depth(TextureViewDimension::D2Array),
                ),
                entry(2, ShaderStages::FRAGMENT, comparison),
                entry(4, ShaderStages::FRAGMENT, depth(TextureViewDimension::D2)),
                entry(5, ShaderStages::FRAGMENT, comparison),
                entry(6, ShaderStages::FRAGMENT, cube),
                entry(
                    7,
                    ShaderStages::FRAGMENT,
                    BindingType::Sampler(SamplerBindingType::Filtering),
                ),
                entry(
                    8,
                    ShaderStages::FRAGMENT,
                    BindingType::Buffer {
                        ty: BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: BufferSize::new(std::mem::size_of::<ObjectLamp>() as u64),
                    },
                ),
                entry(9, ShaderStages::FRAGMENT, cube),
                entry(10, ShaderStages::FRAGMENT, cube),
            ],
        });
        let atlas = atlas.create_view(&TextureViewDescriptor {
            dimension: Some(TextureViewDimension::D2Array),
            ..Default::default()
        });
        let cascade_sampler = device.create_sampler(&SamplerDescriptor {
            label: Some("Lot shadow comparison sampler"),
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            compare: Some(CompareFunction::LessEqual),
            ..Default::default()
        });
        let terrain_sampler = device.create_sampler(&SamplerDescriptor {
            label: Some("Terrain shadow comparison sampler"),
            address_mode_u: AddressMode::ClampToEdge,
            address_mode_v: AddressMode::ClampToEdge,
            mag_filter: FilterMode::Nearest,
            min_filter: FilterMode::Nearest,
            compare: Some(CompareFunction::LessEqual),
            ..Default::default()
        });
        let black_diffuse = device.create_texture(&TextureDescriptor {
            label: Some("Inactive exterior diffuse probe"),
            size: Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 6,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rgba8Unorm,
            usage: TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let diffuse_sampler = device.create_sampler(&SamplerDescriptor {
            label: Some("Exterior diffuse probe sampler"),
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            lod_max_clamp: 0.,
            ..Default::default()
        });
        Self {
            layout,
            atlas,
            cascade_sampler,
            terrain_sampler,
            black_diffuse: cube_texture_view(&black_diffuse),
            diffuse_sampler,
            object_lamps: device.create_buffer(&BufferDescriptor {
                label: Some("Lamps of the objects outdoors"),
                size: (MAX_OBJECT_LAMPS * std::mem::size_of::<ObjectLamp>()) as u64,
                usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            written_lamps: Mutex::default(),
        }
    }

    fn bind(
        &self,
        device: &Device,
        uniform: &Buffer,
        terrain: &TextureView,
        [diffuse, specular, room]: [Option<&TextureView>; 3],
    ) -> BindGroup {
        let entry = |binding, resource| BindGroupEntry { binding, resource };
        device.create_bind_group(&BindGroupDescriptor {
            label: Some("Lot lighting"),
            layout: &self.layout,
            entries: &[
                entry(0, uniform.as_entire_binding()),
                entry(1, BindingResource::TextureView(&self.atlas)),
                entry(2, BindingResource::Sampler(&self.cascade_sampler)),
                entry(4, BindingResource::TextureView(terrain)),
                entry(5, BindingResource::Sampler(&self.terrain_sampler)),
                entry(
                    6,
                    BindingResource::TextureView(diffuse.unwrap_or(&self.black_diffuse)),
                ),
                entry(7, BindingResource::Sampler(&self.diffuse_sampler)),
                entry(8, self.object_lamps.as_entire_binding()),
                entry(
                    9,
                    BindingResource::TextureView(specular.unwrap_or(&self.black_diffuse)),
                ),
                entry(
                    10,
                    BindingResource::TextureView(room.unwrap_or(&self.black_diffuse)),
                ),
            ],
        })
    }
}

fn shadow_texture(device: &Device, label: &str, resolution: u32, layers: u32) -> Texture {
    device.create_texture(&TextureDescriptor {
        label: Some(label),
        size: Extent3d {
            width: resolution,
            height: resolution,
            depth_or_array_layers: layers,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: SHADOW_FORMAT,
        usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    })
}

fn shadow_view(device: &Device, layout: &BindGroupLayout, layer: TextureView) -> ShadowView {
    let matrix = uniform(device, "Shadow projection", 64);
    let bind = device.create_bind_group(&BindGroupDescriptor {
        label: Some("Shadow projection view"),
        layout,
        entries: &[BindGroupEntry {
            binding: 0,
            resource: matrix.as_entire_binding(),
        }],
    });
    ShadowView {
        layer,
        matrix,
        bind,
    }
}

pub(super) fn uniform(device: &Device, label: &str, size: u64) -> Buffer {
    device.create_buffer(&BufferDescriptor {
        label: Some(label),
        size,
        usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn meteor_pipeline(
    device: &Device,
    view: &BindGroupLayout,
    shader: &ShaderModule,
) -> RenderPipeline {
    let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
        label: Some("Meteor shadow projection"),
        bind_group_layouts: &[Some(view)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some("Meteor shadow"),
        layout: Some(&layout),
        vertex: VertexState {
            module: shader,
            entry_point: Some("meteor_shadow"),
            compilation_options: Default::default(),
            buffers: &vertex_layouts(false),
        },
        primitive: PrimitiveState::default(),
        depth_stencil: Some(DepthStencilState {
            format: SHADOW_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: DepthBiasState::default(),
        }),
        multisample: MultisampleState::default(),
        fragment: None,
        multiview_mask: None,
        cache: None,
    })
}

fn scene_pipelines(
    device: &SampledDevice<'_>,
    layout: &PipelineLayout,
    shader: &ShaderModule,
    entry: &str,
    shadow_bias: Option<DepthBiasState>,
    terrain: Option<(&PipelineLayout, &str)>,
) -> MaterialPipelines {
    MaterialPipelines {
        sims: None,
        rugs: [None, None],
        meteor_shadow: None,
        regular: scene_pipeline(
            device,
            layout,
            shader,
            (entry, vertex_entry(false)),
            shadow_bias,
            &vertex_layouts(false),
            None,
        ),
        billboards: scene_pipeline(
            device,
            layout,
            shader,
            (entry, vertex_entry(true)),
            shadow_bias,
            &vertex_layouts(true),
            None,
        ),
        terrain: terrain.map(|(layout, entry)| {
            scene_pipeline(
                device,
                layout,
                shader,
                (entry, "terrain_vertex"),
                None,
                &vertex_layouts(false),
                None,
            )
        }),
        baked_terrain_fog: None,
        street: None,
        lit_billboards: None,
        baked_lot: None,
        depth_only: shadow_bias.is_some(),
    }
}

pub(super) fn scene_pipeline(
    device: &SampledDevice<'_>,
    layout: &PipelineLayout,
    shader: &ShaderModule,
    (entry, vertex): (&str, &str),
    shadow_bias: Option<DepthBiasState>,
    buffers: &[Option<VertexBufferLayout<'_>>],
    mixing: Option<Mixing>,
) -> RenderPipeline {
    let color = [Some(ColorTargetState {
        format: COLOR,
        blend: mixing.as_ref().and_then(|mixing| mixing.blend),
        write_mask: ColorWrites::ALL,
    })];
    let (format, targets, bias) = if let Some(bias) = shadow_bias {
        (SHADOW_FORMAT, &[][..], bias)
    } else {
        (DEPTH, &color[..], DepthBiasState::default())
    };
    // The other vertex programs do not use this constant.
    let nearer = (mixing.as_ref())
        .filter(|mixing| mixing.nearer != 0.)
        .map(|mixing| ("nearer", mixing.nearer));
    let nearer: Vec<_> = nearer.into_iter().collect();
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some(entry),
        layout: Some(layout),
        vertex: VertexState {
            module: shader,
            entry_point: Some(vertex),
            compilation_options: PipelineCompilationOptions {
                constants: &nearer,
                ..Default::default()
            },
            buffers,
        },
        primitive: PrimitiveState {
            cull_mode: mixing.as_ref().and_then(|mixing| mixing.cull),
            ..Default::default()
        },
        depth_stencil: Some(DepthStencilState {
            format,
            depth_write_enabled: Some(mixing.as_ref().is_none_or(|mixing| mixing.writes_depth)),
            depth_compare: Some(CompareFunction::LessEqual),
            stencil: mixing.map(|mixing| mixing.stencil).unwrap_or_default(),
            bias,
        }),
        multisample: MultisampleState::default(),
        fragment: Some(FragmentState {
            module: shader,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets,
        }),
        multiview_mask: None,
        cache: None,
    })
}
