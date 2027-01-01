//! Mirrors that show the scene. The scene is first drawn into a picture of its
//! own from behind the glass, see [`CameraView::mirrored`]. The glass then takes
//! its pixels from the same place of that picture, and the environment probe
//! lies over them where the view is flat to the glass or far from it.
use super::super::pipeline;
use super::super::samples::SampledDevice;
use super::resources::uniform;
use super::{CameraView, GpuCube, GpuMesh, InstanceDraw, PreviewRenderer, RenderTarget};
use crate::preview::MirrorMode;
use glam::Vec3;
use std::sync::{Arc, OnceLock};
use wgpu::*;

/// Glass farther than this many of its radii shows less and less of the scene,
const CLEAR_RADII: f32 = 15.;
/// and none of it after as many metres more.
const FADE: f32 = 10.;

/// A flat piece of glass in the space of the camera.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MirrorGlass {
    pub center: Vec3,
    /// Points to the side that reflects.
    pub normal: Vec3,
    pub radius: f32,
}

impl MirrorGlass {
    /// The inward plane of the reflecting side.
    pub fn plane(&self) -> [f32; 4] {
        self.normal.extend(-self.normal.dot(self.center)).to_array()
    }

    /// The share of the environment probe over the scene, or none for glass
    /// that is seen from behind or out of the reach of reflections.
    pub fn probe_share(&self, eye: [f32; 3]) -> Option<f32> {
        let away = Vec3::from_array(eye) - self.center;
        let distance = away.length();
        let facing = away.dot(self.normal) / distance;
        let clear = (self.radius * CLEAR_RADII - distance + FADE) / FADE;
        (facing > 0. && clear > 0.)
            .then(|| (5. * (1. - facing) - 3.4).clamp(0., 1.) + 1. - clear.min(1.))
            .map(|share| share.min(1.))
    }
}

/// The scene behind one piece of glass, already drawn.
#[derive(Clone, Copy)]
pub struct SceneMirror<'a> {
    pub picture: &'a RenderTarget,
    pub glass: MirrorGlass,
    pub probe_share: f32,
}

/// Asks which glass shows in the picture of a scene and is not behind other
/// things. The answer comes from the GPU some pictures later.
pub struct GlassSight {
    glass: Vec<MirrorGlass>,
    queries: QuerySet,
    resolved: Buffer,
    counts: Buffer,
    /// Whether the counts can be read, once the scene has been drawn.
    arrived: Arc<OnceLock<bool>>,
    asked: OnceLock<()>,
}

impl GlassSight {
    /// A question for one drawing, or none without glass.
    pub fn new(device: &Device, mut glass: Vec<MirrorGlass>) -> Option<Self> {
        glass.truncate(QUERY_SET_MAX_QUERIES as usize);
        let count = glass.len() as u32;
        if count == 0 {
            return None;
        }
        let buffer = |label, usage| {
            device.create_buffer(&BufferDescriptor {
                label: Some(label),
                size: u64::from(count) * u64::from(QUERY_SIZE),
                usage,
                mapped_at_creation: false,
            })
        };
        Some(Self {
            queries: device.create_query_set(&QuerySetDescriptor {
                label: Some("Seen glass"),
                ty: QueryType::Occlusion,
                count,
            }),
            resolved: buffer(
                "Seen glass resolved",
                BufferUsages::QUERY_RESOLVE | BufferUsages::COPY_SRC,
            ),
            counts: buffer(
                "Seen glass readback",
                BufferUsages::COPY_DST | BufferUsages::MAP_READ,
            ),
            glass,
            arrived: Arc::default(),
            asked: OnceLock::new(),
        })
    }

    /// Whether a drawing has taken the question. Without it no answer comes.
    pub fn is_asked(&self) -> bool {
        self.asked.get().is_some()
    }

    /// The glass that the drawing did not show, once the answer is there. The
    /// caller polls the device. Glass counts as seen if the answer is lost.
    pub fn hidden(&self) -> Option<Vec<MirrorGlass>> {
        if !*self.arrived.get()? {
            return Some(Vec::new());
        }
        let Ok(bytes) = self.counts.slice(..).get_mapped_range() else {
            return Some(Vec::new());
        };
        let (counts, _) = bytes.as_chunks::<{ QUERY_SIZE as usize }>();
        let pieces = self.glass.iter().zip(counts);
        Some(
            pieces
                .filter(|(_, &count)| u64::from_le_bytes(count) == 0)
                .map(|(glass, _)| *glass)
                .collect(),
        )
    }

    pub(super) fn queries(&self) -> &QuerySet {
        &self.queries
    }

    /// Reads the counts back after the pass that has drawn the glass.
    pub(super) fn resolve(&self, encoder: &mut CommandEncoder) {
        let count = self.glass.len() as u32;
        encoder.resolve_query_set(&self.queries, 0..count, &self.resolved, 0);
        encoder.copy_buffer_to_buffer(&self.resolved, 0, &self.counts, 0, self.counts.size());
        let arrived = Arc::clone(&self.arrived);
        encoder.map_buffer_on_submit(&self.counts, MapMode::Read, .., move |mapped| {
            let _ = arrived.set(mapped.is_ok());
        });
        let _ = self.asked.set(());
    }
}

pub(super) struct MirrorPass {
    layout: BindGroupLayout,
    sharp: RenderPipeline,
    exterior: RenderPipeline,
    sight_layout: BindGroupLayout,
    sight: RenderPipeline,
}

const GLASS_BYTES: u64 = std::mem::size_of::<[[f32; 4]; 3]>() as u64;

impl MirrorPass {
    pub fn new(device: &SampledDevice<'_>, preview: &PreviewRenderer) -> Self {
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("Mirror shader"),
            source: ShaderSource::Wgsl(
                concat!(
                    include_str!("../../preview.wgsl"),
                    "\n",
                    include_str!("mirror.wgsl")
                )
                .into(),
            ),
        });
        let glass_entry = BindGroupLayoutEntry {
            binding: 1,
            visibility: ShaderStages::FRAGMENT,
            ty: BindingType::Buffer {
                ty: BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: BufferSize::new(GLASS_BYTES),
            },
            count: None,
        };
        let sight_layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("Seen glass layout"),
            entries: &[glass_entry],
        });
        let layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("Mirror scene layout"),
            entries: &[
                BindGroupLayoutEntry {
                    binding: 0,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Texture {
                        sample_type: TextureSampleType::Float { filterable: false },
                        view_dimension: TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                glass_entry,
            ],
        });
        let probe = &preview.surfaces.sharp;
        let pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("Mirror scene pipeline layout"),
            bind_group_layouts: &[
                Some(&preview.view_layout),
                Some(&probe.get_bind_group_layout(1)),
                Some(&probe.get_bind_group_layout(2)),
                Some(&layout),
            ],
            immediate_size: 0,
        });
        let sight_pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("Seen glass pipeline layout"),
            bind_group_layouts: &[Some(&preview.view_layout), None, None, Some(&sight_layout)],
            immediate_size: 0,
        });
        // The probe pass before this one has written the alpha.
        let rgb = ColorWrites::RED | ColorWrites::GREEN | ColorWrites::BLUE;
        let glass = |layout, fragment, writes| {
            pipeline(
                device,
                layout,
                &shader,
                PrimitiveTopology::TriangleList,
                fragment,
                false,
                writes,
            )
        };
        Self {
            sharp: glass(&pipeline_layout, "scene_mirror", rgb),
            exterior: glass(&pipeline_layout, "scene_mirror_exterior", rgb),
            sight: glass(&sight_pipeline_layout, "glass_sight", ColorWrites::empty()),
            layout,
            sight_layout,
        }
    }

    pub fn bind(&self, device: &Device, queue: &Queue, mirror: &SceneMirror<'_>) -> BindGroup {
        let SceneMirror {
            glass, probe_share, ..
        } = mirror;
        let buffer = glass_buffer((device, queue), glass, *probe_share);
        device.create_bind_group(&BindGroupDescriptor {
            label: Some("Mirror scene"),
            layout: &self.layout,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: BindingResource::TextureView(&mirror.picture.color),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: buffer.as_entire_binding(),
                },
            ],
        })
    }

    /// One binding for each piece of glass that `sight` asks for.
    pub fn bind_sight(&self, device: &Device, queue: &Queue, sight: &GlassSight) -> Vec<BindGroup> {
        let pieces = sight.glass.iter().map(|glass| {
            device.create_bind_group(&BindGroupDescriptor {
                label: Some("Seen glass"),
                layout: &self.sight_layout,
                entries: &[BindGroupEntry {
                    binding: 1,
                    resource: glass_buffer((device, queue), glass, 0.).as_entire_binding(),
                }],
            })
        });
        pieces.collect()
    }

    /// Counts the pixels of the bound glass in a mesh.
    pub fn draw_sight(
        &self,
        preview: &PreviewRenderer,
        pass: &mut RenderPass<'_>,
        (mesh, parts, instances): (&GpuMesh, Option<&[usize]>, InstanceDraw),
        glass: &BindGroup,
    ) {
        let Some(mirrors) = &mesh.mirrors else {
            return;
        };
        pass.set_pipeline(&self.sight);
        pass.set_bind_group(0, &preview.view, &[]);
        pass.set_bind_group(3, glass, &[]);
        draw_glass(pass, mesh, &mirrors.ordinals, parts, instances);
    }

    /// Draws the glass of a mesh that is the one of the bound mirror.
    pub fn draw(
        &self,
        preview: &PreviewRenderer,
        pass: &mut RenderPass<'_>,
        (mesh, parts, instances): (&GpuMesh, Option<&[usize]>, InstanceDraw),
        (probe, scene): (Option<&GpuCube>, &BindGroup),
    ) {
        let Some(mirrors) = &mesh.mirrors else {
            return;
        };
        let Some(cube) = probe.or(mirrors.cube.as_deref()) else {
            return;
        };
        pass.set_pipeline(match mirrors.mode {
            MirrorMode::Sharp => &self.sharp,
            MirrorMode::Exterior => &self.exterior,
        });
        pass.set_bind_group(0, &preview.view, &[]);
        pass.set_bind_group(1, &cube.0, &[]);
        pass.set_bind_group(2, &preview.mirrors.camera, &[]);
        pass.set_bind_group(3, scene, &[]);
        draw_glass(pass, mesh, &mirrors.ordinals, parts, instances);
    }
}

fn glass_buffer((device, queue): (&Device, &Queue), glass: &MirrorGlass, share: f32) -> Buffer {
    let bytes = [
        glass.plane(),
        glass.center.extend(glass.radius).to_array(),
        [share, 0., 0., 0.],
    ];
    let buffer = uniform(device, "Mirror glass", GLASS_BYTES);
    queue.write_buffer(&buffer, 0, bytemuck::bytes_of(&bytes));
    buffer
}

fn draw_glass(
    pass: &mut RenderPass<'_>,
    mesh: &GpuMesh,
    ordinals: &[usize],
    parts: Option<&[usize]>,
    instances: InstanceDraw,
) {
    pass.set_vertex_buffer(0, mesh.vertex.slice(..));
    pass.set_index_buffer(mesh.triangles.slice(..), IndexFormat::Uint32);
    for &part in ordinals {
        if parts.is_none_or(|parts| parts.contains(&part)) {
            instances.encode(pass, &mesh.draws[part]);
        }
    }
}

/// The view that [`SceneMirror::picture`] of all this glass is drawn with. The
/// pieces lie in one plane. The mirrors show nothing that is more than `reach`
/// behind them. There is no view of glass that is outside the picture.
pub fn mirror_view(camera: &CameraView, glass: &[MirrorGlass], reach: f32) -> Option<CameraView> {
    let first = glass.first()?;
    let eye = Vec3::from_array(camera.eye());
    let away = (glass.iter())
        .map(|glass| glass.center.distance(eye))
        .fold(0., f32::max);
    let corners = glass.iter().flat_map(|glass| {
        let (u, v) = glass.normal.any_orthonormal_pair();
        [[-1., -1.], [1., -1.], [-1., 1.], [1., 1.]]
            .map(|[a, b]| glass.center + (u * a + v * b) * glass.radius)
    });
    camera.mirrored(first.plane(), corners, away + reach)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The probe covers the glass at a flat angle and from afar, and the scene
    /// shows in between.
    #[test]
    fn the_probe_takes_over_at_flat_angles_and_far_away() {
        let glass = MirrorGlass {
            center: Vec3::ZERO,
            normal: Vec3::Z,
            radius: 1.,
        };
        assert_eq!(glass.probe_share([0., 0., 3.]), Some(0.));
        assert_eq!(glass.probe_share([0., 0., 15.]), Some(0.));
        let half = glass.probe_share([0., 0., 20.]).unwrap();
        assert!((half - 0.5).abs() < 1e-5, "{half}");
        assert_eq!(glass.probe_share([0., 0., 25.]), None);
        assert_eq!(glass.probe_share([0., 0., -3.]), None);
        // A cosine of 0.22 is half way between 0.32 and 0.12.
        let slanted = glass.probe_share([0.22_f32.acos().sin() * 3., 0., 0.66]);
        assert!((slanted.unwrap() - 0.5).abs() < 1e-3, "{slanted:?}");
        assert_eq!(glass.probe_share([3., 0., 0.1]), Some(1.));
    }
}
