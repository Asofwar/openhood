use anyhow::{ensure, Context, Result};
use glam::Vec3;
use wgpu::{util::DeviceExt, *};

use super::world_terrain::{plan_colors, upload_rgba_texture, ColorArrayPlan};
use super::{
    cube_texture_view, samples::SampledDevice, upload_srgb_cube_texture, vertex_layouts, GpuMesh,
    COLOR, DEPTH,
};
use crate::preview::{CameraView, PreparedCube, PreparedTexture};

const PARAMETER_BYTES: usize = std::mem::size_of::<Parameters>();

/// The tint, the horizon away from the sun and towards it, the direction of the
/// sun, then what no hour changes.
type Parameters = [[f32; 4]; 7];

/// The environment maps of the worlds hold colors up to 1.5.
const BRIGHTEST: f32 = 1.5;

/// Parameters for the ordinary clear-day reflective water pass.
#[derive(Clone, Copy, Debug)]
pub struct SeaProfile {
    /// Authored WaterColorTint in RGB.
    pub water_tint: [f32; 3],
    /// Authored horizon away from the sun and towards it.
    pub horizon: [[f32; 3]; 2],
    /// World XZ displacement of the wave sample before applying its texture scale.
    pub wave_offset: [f32; 2],
    /// The installed lot's local-to-world Y rotation in radians.
    pub lot_heading: f32,
    /// Authored ShoreDepthStart, used as the alpha divisor in metres.
    pub transparency_range: f32,
    /// Authored ShoreDepthEnd, subtracted from the depth in metres.
    pub transparency_min: f32,
    /// Repeats per metre of the two wave layers of a pond along world X and Z.
    pub lot_wave_scales: [f32; 4],
    /// Authored steepness of each of these layers.
    pub lot_wave_slopes: [f32; 2],
}

/// Authored textures and parameters for an installed sea surface.
pub struct SeaMaterialSource<'a> {
    /// Largest-first mip chain in native signed RGBA channel byte order.
    pub waves: &'a [PreparedTexture],
    /// Authored exterior sky reflection cube with all supplied mip levels.
    pub reflection: &'a PreparedCube,
    /// Parameters for this scene's supported water profile.
    pub profile: SeaProfile,
}

impl SeaMaterialSource<'_> {
    /// Returns the validated GPU texture and constant-buffer payload.
    pub fn payload_bytes(&self, limits: &Limits) -> Result<usize> {
        Ok(self.plan(limits)?.1)
    }

    fn plan(&self, limits: &Limits) -> Result<(ColorArrayPlan, usize)> {
        ensure!(
            self.profile
                .water_tint
                .into_iter()
                .chain(self.profile.horizon.into_iter().flatten())
                .all(|channel| (0.0..=BRIGHTEST).contains(&channel))
                && (self.profile.lot_wave_scales.into_iter())
                    .chain(self.profile.lot_wave_slopes)
                    .all(f32::is_finite)
                && self.profile.wave_offset.into_iter().all(f32::is_finite)
                && self.profile.lot_heading.is_finite()
                && self.profile.transparency_range.is_finite()
                && self.profile.transparency_range > 0.
                && self.profile.transparency_min.is_finite(),
            "invalid sea material profile"
        );
        ensure!(
            PARAMETER_BYTES as u64 <= limits.max_buffer_size
                && PARAMETER_BYTES as u64 <= limits.max_uniform_buffer_binding_size,
            "sea parameters exceed GPU limits"
        );
        let waves = plan_colors(limits, std::iter::once(self.waves), true)?;
        let reflection = plan_colors(
            limits,
            self.reflection.faces.iter().map(Vec::as_slice),
            true,
        )?;
        let [width, height] = self.reflection.faces[0][0].size;
        ensure!(width == height, "sea reflection cube must be square");
        let bytes = waves
            .bytes
            .checked_add(reflection.bytes)
            .and_then(|bytes| bytes.checked_add(PARAMETER_BYTES))
            .context("sea material size overflow")?;
        Ok((waves, bytes))
    }
}

pub(super) struct SeaSurface {
    pub(super) binding: BindGroup,
    pub(super) kind: WaterKind,
    /// The authored parameters and where the shader reads those of the hour.
    /// A pool has none.
    pub(super) colors: Option<(Buffer, Parameters)>,
}

pub(super) enum WaterKind {
    Sea,
    /// The pond of a lot.
    Lot,
    /// Drawn over a snapshot of the scene, with the view in this buffer.
    Pool(Buffer),
}

pub(super) fn layout(device: &Device) -> BindGroupLayout {
    let entry = |binding, visibility, ty| BindGroupLayoutEntry {
        binding,
        visibility,
        ty,
        count: None,
    };
    let texture = |view_dimension| BindingType::Texture {
        sample_type: TextureSampleType::Float { filterable: true },
        view_dimension,
        multisampled: false,
    };
    let sampler = BindingType::Sampler(SamplerBindingType::Filtering);
    device.create_bind_group_layout(&BindGroupLayoutDescriptor {
        label: Some("Sea material layout"),
        entries: &[
            entry(0, ShaderStages::FRAGMENT, texture(TextureViewDimension::D2)),
            entry(1, ShaderStages::FRAGMENT, sampler),
            entry(
                2,
                ShaderStages::FRAGMENT,
                texture(TextureViewDimension::Cube),
            ),
            entry(3, ShaderStages::FRAGMENT, sampler),
            entry(
                7,
                ShaderStages::VERTEX_FRAGMENT,
                BindingType::Buffer {
                    ty: BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: BufferSize::new(PARAMETER_BYTES as u64),
                },
            ),
            entry(8, ShaderStages::FRAGMENT, texture(TextureViewDimension::D2)),
        ],
    })
}

pub(super) fn upload(
    (device, queue): (&Device, &Queue),
    (layout, rain_rings): (&BindGroupLayout, &TextureView),
    source: &SeaMaterialSource<'_>,
    budget: usize,
    kind: WaterKind,
) -> Result<SeaSurface> {
    let (plan, bytes) = source.plan(&device.limits())?;
    ensure!(bytes <= budget, "sea material exceeds the GPU budget");
    let wave_texture = upload_rgba_texture(
        device,
        queue,
        &plan,
        std::iter::once(source.waves),
        "Signed sea waves",
        TextureFormat::Rgba8Snorm,
    );
    let waves = wave_texture.create_view(&TextureViewDescriptor::default());
    let reflection =
        cube_texture_view(&upload_srgb_cube_texture(device, queue, source.reflection)?);
    let [wr, wg, wb] = source.profile.water_tint;
    let [[dr, dg, db], [lr, lg, lb]] = source.profile.horizon;
    let [slope, fine_slope] = source.profile.lot_wave_slopes;
    let [u, v] = source.profile.wave_offset;
    let (sin, cos) = f64::from(source.profile.lot_heading).sin_cos();
    let authored = [
        [wr, wg, wb, sin as f32],
        [dr, dg, db, cos as f32],
        [lr, lg, lb, 0.],
        [0.; 4],
        [
            u,
            v,
            source.profile.transparency_range,
            source.profile.transparency_min,
        ],
        source.profile.lot_wave_scales,
        [slope, fine_slope, 0., 0.],
    ];
    let parameters = device.create_buffer_init(&util::BufferInitDescriptor {
        label: Some("Sea material"),
        contents: bytemuck::bytes_of(&authored),
        usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
    });
    let sampler = |label, address| {
        device.create_sampler(&SamplerDescriptor {
            label: Some(label),
            address_mode_u: address,
            address_mode_v: address,
            address_mode_w: address,
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            mipmap_filter: MipmapFilterMode::Nearest,
            ..Default::default()
        })
    };
    let waves_sampler = sampler("Sea wave sampling", AddressMode::Repeat);
    let reflection_sampler = sampler("Sea reflection sampling", AddressMode::ClampToEdge);
    let entry = |binding, resource| BindGroupEntry { binding, resource };
    let binding = device.create_bind_group(&BindGroupDescriptor {
        label: Some("Sea material"),
        layout,
        entries: &[
            entry(0, BindingResource::TextureView(&waves)),
            entry(1, BindingResource::Sampler(&waves_sampler)),
            entry(2, BindingResource::TextureView(&reflection)),
            entry(3, BindingResource::Sampler(&reflection_sampler)),
            entry(7, parameters.as_entire_binding()),
            entry(8, BindingResource::TextureView(rain_rings)),
        ],
    });
    Ok(SeaSurface {
        binding,
        kind,
        colors: Some((parameters, authored)),
    })
}

pub(super) fn pipeline(
    device: &SampledDevice<'_>,
    shader: &ShaderModule,
    view: &BindGroupLayout,
    material: &BindGroupLayout,
    light: &BindGroupLayout,
    [vertex_entry, fragment_entry]: [&str; 2],
) -> RenderPipeline {
    let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
        label: Some("Reflective sea pipeline layout"),
        bind_group_layouts: &[Some(view), Some(material), Some(light)],
        immediate_size: 0,
    });
    let [vertex, ..] = vertex_layouts(false);
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some("Reflective sea"),
        layout: Some(&layout),
        vertex: VertexState {
            module: shader,
            entry_point: Some(vertex_entry),
            compilation_options: Default::default(),
            buffers: &[vertex],
        },
        primitive: PrimitiveState::default(),
        depth_stencil: Some(DepthStencilState {
            format: DEPTH,
            depth_write_enabled: Some(false),
            depth_compare: Some(CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: MultisampleState::default(),
        fragment: Some(FragmentState {
            module: shader,
            entry_point: Some(fragment_entry),
            compilation_options: Default::default(),
            targets: &[Some(ColorTargetState {
                format: COLOR,
                blend: Some(BlendState::ALPHA_BLENDING),
                write_mask: ColorWrites::COLOR,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

impl SeaSurface {
    /// Gives the water the light of the view. Without one it keeps its authored
    /// colors, lit from where the scene is.
    pub(super) fn prepare(&self, queue: &Queue, camera: &CameraView, toward_light: Vec3) {
        let Some((buffer, authored)) = &self.colors else {
            return;
        };
        let mut parameters = *authored;
        let mut toward_sun = toward_light.to_array();
        if let Some(light) = camera.water_light {
            let [dark, bright] = light.horizon;
            for (slot, color) in parameters.iter_mut().zip([light.tint, dark, bright]) {
                slot[..3].copy_from_slice(&color);
            }
            toward_sun = light.toward_sun;
        }
        parameters[3][..3].copy_from_slice(&toward_sun);
        queue.write_buffer(buffer, 0, bytemuck::bytes_of(&parameters));
    }

    pub(super) fn draw(&self, pass: &mut RenderPass<'_>, mesh: &GpuMesh, parts: Option<&[usize]>) {
        pass.set_bind_group(1, &self.binding, &[]);
        pass.set_vertex_buffer(0, mesh.vertex.slice(..));
        pass.set_index_buffer(mesh.triangles.slice(..), IndexFormat::Uint32);
        for (index, draw) in mesh.draws.iter().enumerate() {
            if parts.is_none_or(|parts| parts.contains(&index)) {
                pass.draw_indexed(draw.clone(), 0, 0..1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::PixelLayout;

    #[test]
    fn budgets_authored_textures_and_rejects_an_invalid_alpha_divisor() -> Result<()> {
        let pixel = || PreparedTexture {
            size: [1, 1],
            row_pitch: 4,
            layout: PixelLayout::Rgba8,
            data: vec![0, 0, 127, 0],
        };
        let waves = [pixel()];
        let reflection = PreparedCube {
            faces: std::array::from_fn(|_| vec![pixel()]),
        };
        let mut source = SeaMaterialSource {
            waves: &waves,
            reflection: &reflection,
            profile: SeaProfile {
                water_tint: [0.2; 3],
                horizon: [[0.4; 3]; 2],
                wave_offset: [0.; 2],
                lot_heading: 0.,
                transparency_range: 2.,
                transparency_min: 0.,
                lot_wave_scales: [0.1; 4],
                lot_wave_slopes: [0.1; 2],
            },
        };
        let limits = Limits::default();
        assert_eq!(source.payload_bytes(&limits)?, 7 * 4 + PARAMETER_BYTES);
        source.profile.transparency_range = 0.;
        assert!(source.payload_bytes(&limits).is_err());
        Ok(())
    }
}
