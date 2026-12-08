use std::sync::{
    mpsc::{self, Receiver, TryRecvError},
    Arc,
};

use anyhow::{ensure, Context, Result};
use glam::Vec3;
use wgpu::*;

use super::{
    color_pass, draw_batches, prepare_batches, probe_mips, BatchPass, CameraView, GpuCube,
    LightParameters, PreviewRenderer, SceneBatches, SceneLight, SceneRenderer, COLOR, DEPTH,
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

/// Reusable GPU storage and readback for a filtered exterior reflection probe.
///
/// The previous filtered cube remains available while a new raw capture is pending.
pub struct SceneProbe {
    faces: [Face; FACE_COUNT],
    texture: Texture,
    depth: TextureView,
    readback: Buffer,
    readback_pitch: u32,
    resolution: u32,
    pending: Option<Receiver<std::result::Result<(), BufferAsyncError>>>,
    cube: Option<Arc<GpuCube>>,
}

impl SceneProbe {
    /// Allocates a raw cubemap, shared depth attachment, camera uniforms and readback buffer.
    pub fn new(device: &Device, preview: &PreviewRenderer, resolution: u32) -> Result<Self> {
        let limits = device.limits();
        ensure!(
            (1..=MAX_RESOLUTION.min(limits.max_texture_dimension_2d)).contains(&resolution)
                && limits.max_texture_array_layers >= FACE_COUNT as u32,
            "exterior reflection probe exceeds capture limits"
        );
        let readback_pitch =
            (resolution * 4).div_ceil(COPY_BYTES_PER_ROW_ALIGNMENT) * COPY_BYTES_PER_ROW_ALIGNMENT;
        let readback_size = u64::from(readback_pitch) * u64::from(resolution) * FACE_COUNT as u64;
        ensure!(
            readback_size <= limits.max_buffer_size,
            "exterior reflection readback exceeds device limits"
        );
        let readback = device.create_buffer(&BufferDescriptor {
            label: Some("Exterior reflection readback"),
            size: readback_size,
            usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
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
            usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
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
            texture,
            depth,
            readback,
            readback_pitch,
            resolution,
            pending: None,
            cube: None,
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

    /// Estimates peak GPU bytes, reserving both filtered cubes during replacement.
    pub fn resident_bytes(&self) -> u64 {
        let side = u64::from(self.resolution);
        let raw = 4 * (FACE_COUNT as u64 + 1) * side * side;
        let cameras = FACE_COUNT as u64 * CAMERA_BYTES;
        let mip_count = u32::BITS - self.resolution.leading_zeros();
        let texels_per_face: u64 = (0..mip_count)
            .map(|level| {
                let width = side >> level;
                width * width
            })
            .sum();
        let filtered_swap = 2 * 4 * FACE_COUNT as u64 * texels_per_face;
        raw + cameras + self.readback.size() + filtered_swap
    }

    /// Reports whether a raw capture still needs to finish readback and filtering.
    pub fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// Reports whether a complete filtered cube is available for sampling.
    pub fn is_ready(&self) -> bool {
        self.cube.is_some()
    }

    /// Checks readback without waiting and publishes a new cube only after filtering succeeds.
    pub fn poll(
        &mut self,
        (device, queue): (&Device, &Queue),
        preview: &PreviewRenderer,
    ) -> Result<bool> {
        let Some(pending) = &self.pending else {
            return Ok(false);
        };
        if let Err(error) = device.poll(PollType::Poll) {
            self.pending = None;
            self.readback.unmap();
            return Err(error).context("poll exterior reflection readback");
        }
        let completion = pending.try_recv();
        if matches!(completion, Err(TryRecvError::Empty)) {
            return Ok(false);
        }
        self.pending = None;
        let pixels = completion
            .context("exterior reflection readback callback disconnected")
            .and_then(|result| {
                result.context("map exterior reflection readback")?;
                self.read_faces()
            });
        self.readback.unmap();
        let prepared = probe_mips::prepare(pixels?, self.resolution)?;
        self.cube = Some(preview.upload_cube(device, queue, &prepared)?);
        Ok(true)
    }

    fn read_faces(&self) -> Result<[Vec<[u8; 4]>; FACE_COUNT]> {
        let mapped = self.readback.slice(..).get_mapped_range()?;
        let row_bytes = self.resolution as usize * 4;
        let pitch = self.readback_pitch as usize;
        let face_bytes = pitch * self.resolution as usize;
        Ok(std::array::from_fn(|face| {
            mapped[face * face_bytes..(face + 1) * face_bytes]
                .chunks_exact(pitch)
                .flat_map(|row| row[..row_bytes].as_chunks::<4>().0.iter().copied())
                .collect()
        }))
    }

    pub(super) fn captured_cube(&self) -> Option<&GpuCube> {
        self.cube.as_deref()
    }
}

impl SceneRenderer {
    /// Captures the supplied exterior geometry into all six faces of a reusable probe.
    ///
    /// The capture draws static and instanced materials with directional light.
    /// Mirror parts, shadow maps, and timing queries are excluded. A submitted
    /// capture returns true; a pending readback leaves the current capture untouched.
    pub fn capture_probe(
        &self,
        gpu: (&Device, &Queue),
        preview: &PreviewRenderer,
        probe: &mut SceneProbe,
        (camera, probe_yaw): (&CameraView, f32),
        scene: &SceneBatches<'_>,
        light: SceneLight,
    ) -> Result<bool> {
        if probe.is_pending() {
            return Ok(false);
        }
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
            camera_eye: Vec3::from_array(views[0].eye()).extend(0.0).to_array(),
            terrain_projection: [[0.; 4]; 4],
            terrain_fog_parameters: [0.; 4],
            terrain_fog_color: [0.; 4],
            terrain_water_parameters: [0.; 4],
            terrain_water_color: [0.; 4],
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
            pass.set_bind_group(0, &face.camera, &[]);
            pass.set_bind_group(2, &self.resources.lighting, &[]);
            draw_batches(
                preview,
                &mut pass,
                scene,
                BatchPass::Material(&self.resources.probe_color),
            );
        }
        encoder.copy_texture_to_buffer(
            probe.texture.as_image_copy(),
            TexelCopyBufferInfo {
                buffer: &probe.readback,
                layout: TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(probe.readback_pitch),
                    rows_per_image: Some(probe.resolution),
                },
            },
            probe.texture.size(),
        );
        let (sender, receiver) = mpsc::channel();
        encoder.map_buffer_on_submit(&probe.readback, MapMode::Read, .., move |result| {
            let _ = sender.send(result);
        });
        probe.pending = Some(receiver);
        queue.submit([encoder.finish()]);
        Ok(true)
    }
}
