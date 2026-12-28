//! Mirrors that show the scene. The scene is first drawn into a picture of its
//! own from behind the glass, see [`CameraView::mirrored`]. The glass then takes
//! its pixels from the same place of that picture, and the environment probe
//! lies over them where the view is flat to the glass or far from it.
use super::super::pipeline;
use super::resources::uniform;
use super::{CameraView, GpuCube, GpuMesh, InstanceDraw, PreviewRenderer, RenderTarget};
use crate::preview::MirrorMode;
use glam::Vec3;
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

pub(super) struct MirrorPass {
    layout: BindGroupLayout,
    sharp: RenderPipeline,
    exterior: RenderPipeline,
}

const GLASS_BYTES: u64 = std::mem::size_of::<[[f32; 4]; 3]>() as u64;

impl MirrorPass {
    pub fn new(device: &Device, preview: &PreviewRenderer) -> Self {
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
                BindGroupLayoutEntry {
                    binding: 1,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Buffer {
                        ty: BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: BufferSize::new(GLASS_BYTES),
                    },
                    count: None,
                },
            ],
        });
        let probe = &preview.mirrors.sharp;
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
        // The probe pass before this one has written the alpha.
        let rgb = ColorWrites::RED | ColorWrites::GREEN | ColorWrites::BLUE;
        let glass = |fragment| {
            pipeline(
                device,
                &pipeline_layout,
                &shader,
                PrimitiveTopology::TriangleList,
                fragment,
                false,
                rgb,
            )
        };
        Self {
            sharp: glass("scene_mirror"),
            exterior: glass("scene_mirror_exterior"),
            layout,
        }
    }

    pub fn bind(&self, device: &Device, queue: &Queue, mirror: &SceneMirror<'_>) -> BindGroup {
        let SceneMirror {
            glass, probe_share, ..
        } = mirror;
        let bytes = [
            glass.plane(),
            glass.center.extend(glass.radius).to_array(),
            [*probe_share, 0., 0., 0.],
        ];
        let buffer = uniform(device, "Mirror glass", GLASS_BYTES);
        queue.write_buffer(&buffer, 0, bytemuck::bytes_of(&bytes));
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
        pass.set_vertex_buffer(0, mesh.vertex.slice(..));
        pass.set_index_buffer(mesh.triangles.slice(..), IndexFormat::Uint32);
        for &part in &mirrors.ordinals {
            if parts.is_none_or(|parts| parts.contains(&part)) {
                instances.encode(pass, &mesh.draws[part]);
            }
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
