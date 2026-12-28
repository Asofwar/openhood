//! Rings of raindrops on pools, ponds and the sea. One square of water is
//! simulated for the whole world and repeats every four metres. Every few
//! frames a map of drops dents it, and each frame the waves spread two steps.
use std::sync::{Mutex, MutexGuard, PoisonError};

use wgpu::{util::DeviceExt, *};

use super::world_terrain::{plan_colors, upload_rgba_texture};
use super::PreviewRenderer;
use crate::preview::PreparedTexture;

/// Texels along a side of the simulated square.
const SIDE: u32 = 512;
const HEIGHTS: TextureFormat = TextureFormat::Rg16Float;
const NORMALS: TextureFormat = TextureFormat::Rgba16Float;
/// Water at rest: in the middle of the range, without a slope.
const REST: Color = Color {
    r: 0.5,
    g: 0.5,
    b: 0.5,
    a: 1.,
};

/// Frames from one fall of drops to the next at this strength of the rain,
/// from 0 to 1. A cloudburst drops every fourth frame.
pub fn drop_interval(strength: f32) -> u32 {
    let strength = strength.clamp(0., 1.);
    (100. / ((27. * strength - 3.) * strength + 1.)).clamp(4., 100.) as u32
}

pub(super) struct RainRings {
    normals: TextureView,
    state: Mutex<Option<Falling>>,
}

struct Falling {
    simulation: Simulation,
    frame: u32,
    random: u32,
    /// Which of the two heights is the newest.
    newest: usize,
}

struct Simulation {
    fall: Buffer,
    heights: [TextureView; 2],
    /// Read each of the heights.
    bindings: [BindGroup; 2],
    drop: RenderPipeline,
    spread: RenderPipeline,
    steepness: RenderPipeline,
}

fn square(device: &Device, label: &str, format: TextureFormat) -> TextureView {
    let texture = device.create_texture(&TextureDescriptor {
        label: Some(label),
        size: Extent3d {
            width: SIDE,
            height: SIDE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format,
        usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    texture.create_view(&TextureViewDescriptor::default())
}

/// Draws the square anew, or only lays it to rest.
fn fill(
    encoder: &mut CommandEncoder,
    target: &TextureView,
    with: Option<(&RenderPipeline, &BindGroup)>,
) {
    let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
        label: Some("Rain rings"),
        color_attachments: &[Some(RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: Operations {
                load: LoadOp::Clear(REST),
                store: StoreOp::Store,
            },
        })],
        ..Default::default()
    });
    if let Some((pipeline, binding)) = with {
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, binding, &[]);
        pass.draw(0..3, 0..1);
    }
}

impl RainRings {
    pub(super) fn new(device: &Device, queue: &Queue) -> Self {
        let normals = square(device, "Rain ring normals", NORMALS);
        let mut encoder = device.create_command_encoder(&Default::default());
        fill(&mut encoder, &normals, None);
        queue.submit([encoder.finish()]);
        Self {
            normals,
            state: Mutex::default(),
        }
    }

    fn state(&self) -> MutexGuard<'_, Option<Falling>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether raindrops fall on the water.
    pub(super) fn is_falling(&self) -> bool {
        self.state().is_some()
    }

    /// The normals of the rings; flat while it does not rain.
    pub(super) fn normals(&self) -> &TextureView {
        &self.normals
    }
}

impl Simulation {
    fn new((device, queue): (&Device, &Queue), drops: &[PreparedTexture]) -> anyhow::Result<Self> {
        let plan = plan_colors(&device.limits(), std::iter::once(drops), false)?;
        let drops = upload_rgba_texture(
            device,
            queue,
            &plan,
            std::iter::once(drops),
            "Raindrops on water",
            TextureFormat::Rgba8Unorm,
        );
        let drops = drops.create_view(&TextureViewDescriptor {
            dimension: Some(TextureViewDimension::D2),
            ..Default::default()
        });
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("Rain rings"),
            source: ShaderSource::Wgsl(include_str!("rain_rings.wgsl").into()),
        });
        let texture = BindingType::Texture {
            sample_type: TextureSampleType::Float { filterable: true },
            view_dimension: TextureViewDimension::D2,
            multisampled: false,
        };
        let uniform = BindingType::Buffer {
            ty: BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let types = [
            texture,
            texture,
            BindingType::Sampler(SamplerBindingType::Filtering),
            uniform,
        ];
        let entries: Vec<_> = (0..)
            .zip(types)
            .map(|(binding, ty)| BindGroupLayoutEntry {
                binding,
                visibility: ShaderStages::FRAGMENT,
                ty,
                count: None,
            })
            .collect();
        let group = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("Rain rings"),
            entries: &entries,
        });
        let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("Rain rings"),
            bind_group_layouts: &[Some(&group)],
            immediate_size: 0,
        });
        let pipeline = |entry, format: TextureFormat| {
            device.create_render_pipeline(&RenderPipelineDescriptor {
                label: Some("Rain rings"),
                layout: Some(&layout),
                vertex: VertexState {
                    module: &shader,
                    entry_point: Some("whole"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: PrimitiveState::default(),
                depth_stencil: None,
                multisample: MultisampleState::default(),
                fragment: Some(FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(format.into())],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let wrapping = device.create_sampler(&SamplerDescriptor {
            label: Some("Rain rings"),
            address_mode_u: AddressMode::Repeat,
            address_mode_v: AddressMode::Repeat,
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..Default::default()
        });
        let fall = device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("Rain rings"),
            contents: bytemuck::bytes_of(&[0f32; 4]),
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        });
        let heights = [(); 2].map(|()| square(device, "Rain ring heights", HEIGHTS));
        let bindings = heights.each_ref().map(|surface| {
            let resources = [
                BindingResource::TextureView(surface),
                BindingResource::TextureView(&drops),
                BindingResource::Sampler(&wrapping),
                fall.as_entire_binding(),
            ];
            let entries: Vec<_> = (0..)
                .zip(resources)
                .map(|(binding, resource)| BindGroupEntry { binding, resource })
                .collect();
            device.create_bind_group(&BindGroupDescriptor {
                label: Some("Rain rings"),
                layout: &group,
                entries: &entries,
            })
        });
        Ok(Self {
            drop: pipeline("drop", HEIGHTS),
            spread: pipeline("spread", HEIGHTS),
            steepness: pipeline("steepness", NORMALS),
            fall,
            heights,
            bindings,
        })
    }
}

impl Falling {
    fn random(&mut self) -> f32 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 17;
        self.random ^= self.random << 5;
        self.random as f32 / u32::MAX as f32
    }

    /// Draws the newest height over the other one, which then is the newest.
    fn turn(&mut self, encoder: &mut CommandEncoder, drops: bool) {
        let simulation = &self.simulation;
        let pipeline = if drops {
            &simulation.drop
        } else {
            &simulation.spread
        };
        let from = &simulation.bindings[self.newest];
        self.newest ^= 1;
        let heights = &simulation.heights[self.newest];
        fill(encoder, heights, Some((pipeline, from)));
    }
}

impl PreviewRenderer {
    /// Moves the rings on water on by one frame of rain of this strength, from
    /// 0 to 1. `drops` gives the installed map of drops, asked for once a rain.
    pub fn rain_on_water(
        &self,
        (device, queue): (&Device, &Queue),
        (strength, seconds): (f32, f32),
        drops: impl FnOnce() -> anyhow::Result<Vec<PreparedTexture>>,
    ) -> anyhow::Result<()> {
        let mut state = self.rain_rings.state();
        let mut encoder = device.create_command_encoder(&Default::default());
        let falling = match &mut *state {
            Some(falling) => falling,
            None => {
                let simulation = Simulation::new((device, queue), &drops()?)?;
                fill(&mut encoder, &simulation.heights[0], None);
                state.insert(Falling {
                    simulation,
                    frame: 0,
                    random: 0x9E37_79B9,
                    newest: 0,
                })
            }
        };
        let fall = [falling.random(), falling.random(), seconds, 0.];
        queue.write_buffer(&falling.simulation.fall, 0, bytemuck::bytes_of(&fall));
        if falling.frame % drop_interval(strength) == 0 {
            falling.turn(&mut encoder, true);
        }
        falling.frame = falling.frame.wrapping_add(1);
        falling.turn(&mut encoder, false);
        // The water shows the first of the two steps.
        let shown = &falling.simulation.bindings[falling.newest];
        let steepness = &falling.simulation.steepness;
        fill(
            &mut encoder,
            &self.rain_rings.normals,
            Some((steepness, shown)),
        );
        falling.turn(&mut encoder, false);
        queue.submit([encoder.finish()]);
        Ok(())
    }

    /// Lays the water to rest when the rain is over.
    pub fn dry_water(&self, (device, queue): (&Device, &Queue)) {
        if self.rain_rings.state().take().is_some() {
            let mut encoder = device.create_command_encoder(&Default::default());
            fill(&mut encoder, &self.rain_rings.normals, None);
            queue.submit([encoder.finish()]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stronger_rain_drops_more_often() {
        assert_eq!(
            [0., 0.05, 0.2, 0.5, 1., 7.].map(drop_interval),
            [100, 100, 67, 16, 4, 4]
        );
    }
}
