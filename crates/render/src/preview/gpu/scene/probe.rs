use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{ensure, Context, Result};
use glam::Vec3;
use wgpu::*;

use super::{
    color_pass, draw_batches, prepare_batches, BatchPass, CameraView, GpuCube, LightParameters,
    PreviewRenderer, SceneBatches, SceneLight, SceneRenderer, COLOR, DEPTH,
};
use crate::gpu_texture::image;

const MAX_RESOLUTION: u32 = 512;
const FACE_COUNT: usize = 6;
const CAMERA_BYTES: u64 = 64;
const CLEAR_CHANNEL: f64 = 32.0 / 255.0;

struct Face {
    color: TextureView,
    matrix: Buffer,
    camera: BindGroup,
}

/// Reusable GPU storage for the raw exterior reflection capture.
///
/// Only mip zero is rendered. The game's separate filtering and seam pass for
/// the final reflection probe is not part of this capture.
pub struct SceneProbe {
    faces: [Face; FACE_COUNT],
    depth: TextureView,
    cube: GpuCube,
    resolution: u32,
    captured: AtomicBool,
}

impl SceneProbe {
    /// Allocates a square cubemap, six camera uniforms and one shared depth attachment.
    pub fn new(device: &Device, preview: &PreviewRenderer, resolution: u32) -> Result<Self> {
        let limits = device.limits();
        ensure!(
            (1..=MAX_RESOLUTION.min(limits.max_texture_dimension_2d)).contains(&resolution)
                && limits.max_texture_array_layers >= FACE_COUNT as u32,
            "exterior reflection probe exceeds capture limits"
        );
        let texture = device.create_texture(&TextureDescriptor {
            label: Some("Exterior reflection capture"),
            size: Extent3d {
                width: resolution,
                height: resolution,
                depth_or_array_layers: FACE_COUNT as u32,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: COLOR,
            usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let depth = image(
            device,
            [resolution; 2],
            DEPTH,
            TextureUsages::RENDER_ATTACHMENT,
        )
        .create_view(&TextureViewDescriptor::default());
        let faces = std::array::from_fn(|index| {
            let color = texture.create_view(&TextureViewDescriptor {
                dimension: Some(TextureViewDimension::D2),
                usage: Some(TextureUsages::RENDER_ATTACHMENT),
                base_array_layer: index as u32,
                array_layer_count: Some(1),
                ..Default::default()
            });
            let matrix = device.create_buffer(&BufferDescriptor {
                label: Some("Exterior reflection face matrix"),
                size: CAMERA_BYTES,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let camera = device.create_bind_group(&BindGroupDescriptor {
                label: Some("Exterior reflection face camera"),
                layout: &preview.view_layout,
                entries: &[BindGroupEntry {
                    binding: 0,
                    resource: matrix.as_entire_binding(),
                }],
            });
            Face {
                color,
                matrix,
                camera,
            }
        });
        Ok(Self {
            faces,
            depth,
            cube: preview.mirrors.bind_cube(device, &texture),
            resolution,
            captured: AtomicBool::new(false),
        })
    }

    /// Returns the world-axis face views in +X, -X, +Y, -Y, +Z, -Z order.
    ///
    /// The supplied camera eye is in scene space, and yaw rotates scene axes
    /// into the installed world's axes.
    pub fn views(camera: &CameraView, probe_yaw: f32) -> Result<[CameraView; FACE_COUNT]> {
        ensure!(probe_yaw.is_finite(), "invalid reflection probe yaw");
        let eye = Vec3::from_array(camera.eye()) + Vec3::Y * 30.0;
        let views = CameraView::cube_faces(eye, probe_yaw, [0.1, 500.0]);
        ensure!(
            views
                .iter()
                .flat_map(|view| view.matrix.iter().flatten())
                .all(|value| value.is_finite()),
            "invalid reflection probe eye"
        );
        Ok(views)
    }

    /// Estimates resident bytes for face texels, one depth attachment and camera uniforms.
    pub fn resident_bytes(&self) -> u64 {
        let side = u64::from(self.resolution);
        4 * (FACE_COUNT as u64 + 1) * side * side + FACE_COUNT as u64 * CAMERA_BYTES
    }

    pub(super) fn captured_cube(&self) -> Option<&GpuCube> {
        self.captured.load(Ordering::Acquire).then_some(&self.cube)
    }
}

impl SceneRenderer {
    /// Captures the supplied exterior geometry into all six faces of a reusable probe.
    ///
    /// The capture draws static and instanced materials with directional light.
    /// Mirror parts, shadow maps, and timing queries are excluded.
    pub fn capture_probe(
        &self,
        gpu: (&Device, &Queue),
        preview: &PreviewRenderer,
        probe: &SceneProbe,
        (camera, probe_yaw): (&CameraView, f32),
        scene: &SceneBatches<'_>,
        light: SceneLight,
    ) -> Result<()> {
        let (device, queue) = gpu;
        let views = SceneProbe::views(camera, probe_yaw)?;
        let light_direction = Vec3::from_array(light.toward_light)
            .try_normalize()
            .context("invalid light direction")?;
        prepare_batches(queue, scene)?;
        let params = LightParameters {
            projections: Default::default(),
            camera_depth: [0.0; 4],
            toward_light: light_direction.extend(0.0).to_array(),
            splits: [0.0; 4],
            blend_starts: [0.0; 4],
        };
        queue.write_buffer(
            &self.resources.lighting_buffer,
            0,
            bytemuck::bytes_of(&params),
        );
        let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor {
            label: Some("Exterior reflection faces"),
        });
        let clear = Color {
            r: CLEAR_CHANNEL,
            g: CLEAR_CHANNEL,
            b: CLEAR_CHANNEL,
            a: 1.0,
        };
        for (face, view) in probe.faces.iter().zip(views) {
            queue.write_buffer(&face.matrix, 0, bytemuck::bytes_of(&view.matrix));
            let mut pass = color_pass(
                &mut encoder,
                &face.color,
                &probe.depth,
                "Exterior reflection face",
                clear,
                None,
            );
            pass.set_pipeline(&self.resources.probe_color);
            pass.set_bind_group(0, &face.camera, &[]);
            pass.set_bind_group(2, &self.resources.lighting, &[]);
            draw_batches(preview, &mut pass, scene, BatchPass::Material);
        }
        queue.submit([encoder.finish()]);
        probe.captured.store(true, Ordering::Release);
        Ok(())
    }
}
