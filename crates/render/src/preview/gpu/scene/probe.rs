use std::borrow::Cow;
use std::sync::{
    mpsc::{self, Receiver, TryRecvError},
    Arc,
};
use std::time::{Duration, Instant};

use anyhow::{ensure, Context, Result};
use glam::Vec3;
use wgpu::*;

use super::super::samples::SampledDevice;
use super::super::{cube_texture_view, upload_cube_texture};
use super::sky::SkyReflectionPass;
use super::{
    color_pass, diffuse_probe, draw_batches, prepare_batches, probe_mips, BatchPass, CameraView,
    GpuCube, LightParameters, PreviewRenderer, SceneBatches, SceneLight, SceneRenderer, COLOR,
    DEPTH,
};
use crate::gpu_texture::image;
use crate::preview::{PreparedCube, SkyGradient};

const MAX_RESOLUTION: u32 = 512;
const FACE_COUNT: usize = 6;
const CAMERA_BYTES: u64 = 64;
const CLEAR_CHANNEL: f64 = 32.0 / 255.0;
/// The filter takes about 3 ms, and a fade changes it with every frame.
const REFILTER_EVERY: Duration = Duration::from_millis(250);
const DIFFUSE_SWAP_BYTES: u64 = 2 * 4 * FACE_COUNT as u64 * 32 * 32;

struct Face {
    color: TextureView,
    matrix: Buffer,
    camera: BindGroup,
}

struct ExteriorDiffuse {
    fallback_bytes: u64,
    fallback_source: Option<PreparedCube>,
    fallback: Option<TextureView>,
    captured: Option<TextureView>,
}

struct ExteriorSky {
    gradient: SkyGradient,
    reference_bytes: u64,
    reference: Option<PreparedCube>,
    pass: Option<SkyReflectionPass>,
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
    room: Option<Arc<GpuCube>>,
    diffuse: Option<ExteriorDiffuse>,
    sky: Option<ExteriorSky>,
    raw_capture_color: bool,
    diffuse_filter: [f32; 2],
    /// The light the captures from now on are for.
    light: CaptureLight,
    /// The capture before the last one, as long as it still shows, and the last.
    captures: [Option<Capture>; 2],
    /// How much the last capture shows against the one before, of 255.
    blend: u8,
    /// The blend that is uploaded.
    shown: Option<u8>,
    refilter: Refilter,
}

/// The light of the hour that a capture is for.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CaptureLight {
    /// Ambient light from above and below that the diffuse cube starts from.
    pub dome: [[f32; 3]; 2],
    /// Color of the sun or the moon. Without one the capture keeps the plain
    /// white light of a model.
    pub sun: Option<[f32; 3]>,
}

/// A finished capture and what is made of it.
struct Capture {
    /// The unfiltered faces.
    pixels: [Vec<[u8; 4]>; FACE_COUNT],
    dome: [[f32; 3]; 2],
    specular: PreparedCube,
    diffuse: Option<PreparedCube>,
}

/// The reflection is taken this many metres above the camera of the scene.
const ABOVE_CAMERA: f32 = 30.;
/// The sky changes in steps of this many 255ths from one capture to the next.
const BLEND_STEP: u8 = 4;

/// When the last capture gets a changed filter.
#[derive(Default)]
struct Refilter(Option<Instant>);

impl Refilter {
    fn changed(&mut self, now: Instant) {
        self.0.get_or_insert(now + REFILTER_EVERY);
    }

    fn take_due(&mut self, now: Instant) -> bool {
        self.0.take_if(|due| *due <= now).is_some()
    }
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
            room: None,
            diffuse: None,
            sky: None,
            raw_capture_color: false,
            diffuse_filter: diffuse_probe::STOCK_FILTER,
            light: CaptureLight::default(),
            captures: [None, None],
            blend: u8::MAX,
            shown: None,
            refilter: Refilter::default(),
        })
    }

    /// Returns the world-axis face views in +X, -X, +Y, -Y, +Z, -Z order.
    ///
    /// The supplied camera eye is in scene space, and yaw rotates scene axes
    /// into the installed world's axes.
    pub fn views(camera: &CameraView, probe_yaw: f32) -> Result<[CameraView; FACE_COUNT]> {
        ensure!(probe_yaw.is_finite(), "invalid reflection probe yaw");
        let eye = Vec3::from_array(camera.eye()) + Vec3::Y * ABOVE_CAMERA;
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
        let diffuse = self
            .diffuse
            .as_ref()
            .map_or(0, |diffuse| diffuse.fallback_bytes + DIFFUSE_SWAP_BYTES);
        raw + cameras + self.readback.size() + filtered_swap + diffuse + self.capture_sky_bytes()
    }

    /// Estimates peak GPU bytes with the supplied sky reference in place.
    pub fn resident_bytes_with_capture_sky(&self, reference: &PreparedCube) -> u64 {
        self.resident_bytes() - self.capture_sky_bytes()
            + prepared_cube_bytes(reference)
            + SkyReflectionPass::PARAMETER_BYTES
    }

    /// Configures the authored gradient and reference cube for exterior sky capture.
    pub fn configure_capture_sky(&mut self, gradient: SkyGradient, reference: PreparedCube) {
        let reference_bytes = prepared_cube_bytes(&reference);
        self.sky = Some(ExteriorSky {
            gradient,
            reference_bytes,
            reference: Some(reference),
            pass: None,
        });
    }

    /// Replaces the gradient of a configured sky for the next capture.
    pub fn set_capture_gradient(&mut self, gradient: SkyGradient) {
        if let Some(sky) = &mut self.sky {
            sky.gradient = gradient;
        }
    }

    /// The light of the next capture. It must not change while one runs.
    pub fn set_capture_light(&mut self, light: CaptureLight) {
        self.light = light;
    }

    /// How much the last capture shows against the one before it, from zero
    /// to one. The next [`Self::poll`] applies it.
    pub fn set_capture_blend(&mut self, weight: f32) {
        let steps = f32::from(u8::MAX / BLEND_STEP);
        let step = (weight.clamp(0., 1.) * steps) as u8;
        self.blend = if weight >= 1. {
            u8::MAX
        } else {
            step * BLEND_STEP
        };
    }

    /// Reports whether the sky reference has been uploaded for a capture.
    pub fn has_capture_sky(&self) -> bool {
        self.sky.as_ref().is_some_and(|sky| sky.pass.is_some())
    }

    /// Selects the unencoded color used by the native probe before presentation.
    pub fn set_raw_capture_color(&mut self, raw: bool) {
        self.raw_capture_color = raw;
    }

    /// Select saturation and grayscale intensity before quantization. The next
    /// [`Self::poll`] applies them to the last capture, and one that is still
    /// running takes them at its end.
    pub fn set_diffuse_filter(&mut self, filter: [f32; 2]) {
        let mut next = diffuse_probe::STOCK_FILTER;
        for (component, value) in next.iter_mut().zip(filter) {
            if value.is_finite() && value >= 0. {
                *component = value;
            }
        }
        if self.diffuse_filter != next {
            self.refilter.changed(Instant::now());
        }
        self.diffuse_filter = next;
    }

    fn capture_sky_bytes(&self) -> u64 {
        self.sky.as_ref().map_or(0, |sky| {
            sky.reference_bytes + SkyReflectionPass::PARAMETER_BYTES
        })
    }

    /// Uses a stock clear-noon dome and installed reserve cube for distant terrain.
    pub fn configure_exterior_diffuse(
        &mut self,
        dome: [[f32; 3]; 2],
        fallback: PreparedCube,
    ) -> Result<()> {
        ensure!(
            (dome.iter().flatten()).all(|value| value.is_finite() && *value >= 0.),
            "invalid exterior diffuse dome"
        );
        let fallback_bytes = prepared_cube_bytes(&fallback);
        self.light.dome = dome;
        self.diffuse = Some(ExteriorDiffuse {
            fallback_bytes,
            fallback_source: Some(fallback),
            fallback: None,
            captured: None,
        });
        Ok(())
    }

    /// Releases the additional exterior diffuse resources.
    pub fn clear_exterior_diffuse(&mut self) {
        self.diffuse = None;
    }

    /// Makes the reserve cube available on the first frame of an enabled scene.
    pub fn prepare_diffuse_fallback(&mut self, (device, queue): (&Device, &Queue)) -> Result<()> {
        if let Some(diffuse) = &mut self.diffuse {
            if let Some(source) = diffuse.fallback_source.take() {
                diffuse.fallback = Some(cube_texture_view(&upload_cube_texture(
                    device, queue, &source,
                )?));
            }
        }
        Ok(())
    }

    /// Reports whether diffuse light comes from a completed capture.
    pub fn has_captured_exterior_diffuse(&self) -> bool {
        self.diffuse
            .as_ref()
            .is_some_and(|diffuse| diffuse.captured.is_some())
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
    ///
    /// `arrived` is asked when a capture is finished: how much it shows at
    /// first against the one before it, as in [`Self::set_capture_blend`].
    pub fn poll(
        &mut self,
        (device, queue): (&Device, &Queue),
        preview: &PreviewRenderer,
        arrived: impl FnOnce() -> f32,
    ) -> Result<bool> {
        if self.refilter.take_due(Instant::now()) {
            let filter = self.diffuse_filter;
            for capture in self.captures.iter_mut().flatten() {
                if capture.diffuse.is_some() {
                    capture.filter(self.resolution, filter)?;
                }
            }
            self.shown = None;
        }
        self.show((device, queue), preview)?;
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
        let pixels = pixels?;
        let mut capture = Capture {
            specular: probe_mips::prepare(pixels.clone(), self.resolution)?,
            pixels,
            dome: self.light.dome,
            diffuse: None,
        };
        let filtered = if self.diffuse.is_some() {
            capture.filter(self.resolution, self.diffuse_filter)
        } else {
            Ok(())
        };
        self.captures.rotate_left(1);
        self.captures[1] = Some(capture);
        self.set_capture_blend(arrived());
        self.shown = None;
        self.refilter = Refilter::default();
        self.show((device, queue), preview)?;
        filtered?;
        Ok(true)
    }

    /// Uploads the captures in their present blend unless it is shown already.
    fn show(
        &mut self,
        (device, queue): (&Device, &Queue),
        preview: &PreviewRenderer,
    ) -> Result<()> {
        if self.shown == Some(self.blend) {
            return Ok(());
        }
        let [before, Some(last)] = &self.captures else {
            return Ok(());
        };
        self.shown = Some(self.blend);
        let before = before.as_ref().filter(|_| self.blend < u8::MAX);
        let specular = before.map(|before| blend(&before.specular, &last.specular, self.blend));
        let specular = specular.as_ref().unwrap_or(&last.specular);
        self.cube = Some(preview.upload_cube(device, queue, specular)?);
        if let Some((state, cube)) = self.diffuse.as_mut().zip(last.diffuse.as_ref()) {
            let blended = (before.and_then(|before| before.diffuse.as_ref()))
                .map(|before| blend(before, cube, self.blend));
            let cube = blended.as_ref().unwrap_or(cube);
            state.captured = Some(cube_texture_view(&upload_cube_texture(
                device, queue, cube,
            )?));
        }
        Ok(())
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

    pub(in crate::preview::gpu) fn captured_cube(&self) -> Option<&GpuCube> {
        self.cube.as_deref()
    }

    /// What shining objects in rooms reflect, whether or not a capture is done.
    /// The caller counts the memory of the cube.
    pub fn set_room_cube(&mut self, cube: Option<Arc<GpuCube>>) {
        self.room = cube;
    }

    pub(super) fn room_cube(&self) -> Option<&GpuCube> {
        self.room.as_deref()
    }

    pub(super) fn diffuse_cube(&self) -> Option<&TextureView> {
        let diffuse = self.diffuse.as_ref()?;
        diffuse.captured.as_ref().or(diffuse.fallback.as_ref())
    }
}

impl Capture {
    fn filter(&mut self, resolution: u32, filter: [f32; 2]) -> Result<()> {
        let [top, bottom] = self.dome;
        let cube = diffuse_probe::prepare(&self.pixels, resolution, top, bottom, filter)
            .context("filter exterior diffuse capture")?;
        self.diffuse = Some(cube);
        Ok(())
    }
}

/// Two cubes of one size, `weight` of 255 of the second one. The original
/// divides by 256, which makes a blended cube up to one level darker.
fn blend(before: &PreparedCube, last: &PreparedCube, weight: u8) -> PreparedCube {
    let mut cube = last.clone();
    let [old, new] = [u8::MAX - weight, weight].map(u16::from);
    let mips = (cube.faces.iter_mut().flatten()).zip(before.faces.iter().flatten());
    for (mip, before) in mips {
        for (byte, &before) in mip.data.iter_mut().zip(&before.data) {
            *byte = ((u16::from(before) * old + u16::from(*byte) * new) >> 8) as u8;
        }
    }
    cube
}

fn prepared_cube_bytes(cube: &PreparedCube) -> u64 {
    cube.faces
        .iter()
        .flatten()
        .map(|mip| mip.data.len() as u64)
        .sum()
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
        let views = SceneProbe::views(camera, probe_yaw)?;
        for face in 0..FACE_COUNT {
            self.capture_probe_face(gpu, preview, probe, (&views, probe_yaw, face), scene, light)?;
        }
        Ok(true)
    }

    /// Captures one face, so that a frame need not encode the scene six times.
    /// The faces go in order with the same [`SceneProbe::views`]. The last one
    /// starts the readback; until then the probe shows its previous cube.
    pub fn capture_probe_face(
        &self,
        (device, queue): (&Device, &Queue),
        preview: &PreviewRenderer,
        probe: &mut SceneProbe,
        (views, probe_yaw, index): (&[CameraView; FACE_COUNT], f32, usize),
        scene: &SceneBatches<'_>,
        light: SceneLight,
    ) -> Result<()> {
        ensure!(!probe.is_pending(), "the last capture is still being read");
        let (face, view) = probe
            .faces
            .get(index)
            .zip(views.get(index))
            .context("a reflection probe has six faces")?;
        if let Some(sky) = &mut probe.sky {
            if let Some(reference) = sky.reference.as_ref() {
                let dome = self.resources.sky(&SampledDevice::single(device));
                sky.pass = Some(SkyReflectionPass::new((device, queue), dome, reference)?);
                sky.reference = None;
            }
        }
        let sky = probe
            .sky
            .as_ref()
            .and_then(|sky| sky.pass.as_ref().map(|pass| (pass, sky.gradient)));
        let dome = self.resources.sky(&SampledDevice::single(device));
        let light_direction = Vec3::from_array(light.toward_light)
            .try_normalize()
            .context("invalid light direction")?;
        prepare_batches(queue, scene)?;
        // Until the first capture is done the reserve cube lights the scene.
        let hour = probe.light.sun.zip(probe.diffuse_cube());
        let (sin, cos) = probe_yaw.sin_cos();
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
            diffuse_probe: [u8::from(hour.is_some()) as f32, sin, cos, 0.],
            raw_color: [u8::from(probe.raw_capture_color) as f32, 0., 0., 0.],
            sun_color: Vec3::from_array(hour.map_or([1.; 3], |(sun, _)| sun))
                .extend(1.)
                .to_array(),
            probe_light: [1., 0., 0., 0.],
            lot_tint: [1., 1., 1., 0.],
            black_light: [[0.; 4]; 2],
        };
        queue.write_buffer(
            &self.resources.lighting_buffer,
            0,
            bytemuck::bytes_of(&params),
        );
        let lighting = hour.map_or_else(
            || Cow::Borrowed(&self.resources.lighting),
            |_| {
                self.resources
                    .lighting_for_scene(device, None, Some(&*probe))
            },
        );
        let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor {
            label: Some("Exterior reflection face"),
        });
        let clear = Color {
            r: CLEAR_CHANNEL,
            g: CLEAR_CHANNEL,
            b: CLEAR_CHANNEL,
            a: 1.0,
        };
        // All six views have the same eye for the vertex distance term.
        preview.write_camera(queue, &views[0], probe_yaw);
        {
            queue.write_buffer(&face.matrix, 0, bytemuck::bytes_of(&view.matrix));
            let sky_face = sky.map(|(sky, gradient)| {
                // The sky stays round the camera of the scene.
                let eye = Vec3::from_array(view.eye()) - Vec3::Y * ABOVE_CAMERA;
                let shown = sky.write_face(queue, index, view, (gradient, eye, probe_yaw));
                (sky, shown)
            });
            let mut pass = color_pass(
                &mut encoder,
                &face.color,
                &probe.depth,
                "Exterior reflection face",
                clear,
                None,
            );
            if let Some((sky, shown)) = sky_face {
                let material = self.resources.sky_material.get();
                sky.draw_face(&mut pass, index, (dome, material), shown);
            }
            pass.set_bind_group(0, &face.camera, &[]);
            pass.set_bind_group(2, lighting.as_ref(), &[]);
            draw_batches(
                preview,
                &mut pass,
                scene,
                BatchPass::Material(&self.resources.probe_color, None, None),
            );
            draw_batches(
                preview,
                &mut pass,
                scene,
                BatchPass::DropShadow(&preview.surfaces),
            );
        }
        if index + 1 < FACE_COUNT {
            queue.submit([encoder.finish()]);
            return Ok(());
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
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::{
        CascadeSettings, InteriorLightmapPart, LightmapUse, PixelLayout, PreparedMesh,
        PreparedTexture, SkyBodies, SkyClouds, SkyMaterialSource, StaticBatch, Vertex,
    };

    /// A quad of two draw ranges in front of the +Z face.
    fn quad() -> PreparedMesh {
        let corners = [[-4., 26.], [4., 26.], [4., 34.], [-4., 34.]];
        PreparedMesh {
            takes_lamps: true,
            vertices: corners
                .map(|[x, y]| Vertex {
                    position: [x, y, 8.],
                    normal: [0., 0., -1.],
                    uv: [0.; 2],
                })
                .into(),
            triangles: vec![0, 1, 2, 0, 2, 3, 0, 2, 1, 0, 3, 2],
            lines: vec![0, 1],
            parts: vec![0..6, 6..12],
            drop_shadows: Vec::new(),
            rugs: Vec::new(),
            plain_colors: Vec::new(),
            indicators: Vec::new(),
            center: [0., 30., 8.],
            radius: 6.,
        }
    }

    #[test]
    fn a_fade_has_the_same_steps_at_every_frame_rate() {
        let start = Instant::now();
        let steps = |rate: u32| {
            let mut refilter = Refilter::default();
            let frames = (0..6 * rate).map(|n| (n, start + Duration::from_secs(1) * n / rate));
            let due = frames.filter(|&(n, now)| {
                if n < 5 * rate {
                    refilter.changed(now);
                }
                refilter.take_due(now)
            });
            due.count()
        };
        let steps = [20, 30, 60].map(steps);
        assert!(steps.iter().all(|n| (17..=20).contains(n)), "{steps:?}");
    }

    #[test]
    #[ignore = "requires a local wgpu adapter"]
    fn a_new_filter_uses_the_faces_of_the_last_capture() -> Result<()> {
        let instance = Instance::new(InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let gpu = (&device, &queue);
        let preview = PreviewRenderer::new(&device, &queue);
        let renderer = SceneRenderer::new(&device, &preview, CascadeSettings::default())?;
        let mut probe = SceneProbe::new(&device, &preview, 16)?;
        let gray = || PreparedTexture {
            size: [1, 1],
            row_pitch: 4,
            layout: PixelLayout::Rgba8,
            data: vec![128, 128, 128, 255],
        };
        let fallback = PreparedCube {
            faces: std::array::from_fn(|_| vec![gray()]),
        };
        probe.configure_exterior_diffuse([[0.5; 3]; 2], fallback)?;
        let camera = CameraView::look_at([0., 0., 3.], [0.; 3], 1., [0.1, 100.])?;
        let scene = SceneBatches {
            surfaces: &[],
            objects: None,
        };
        let light = SceneLight::default();
        // Without a capture there is nothing to filter yet.
        probe.set_diffuse_filter([0.1, 0.5]);
        assert!(!probe.poll(gpu, &preview, || 1.)?);
        assert!(!probe.has_captured_exterior_diffuse());
        renderer.capture_probe(gpu, &preview, &mut probe, (&camera, 0.), &scene, light)?;
        // A change during the capture is part of its result.
        probe.set_diffuse_filter([0.2, 0.5]);
        assert!(probe.is_pending());
        device.poll(PollType::wait_indefinitely())?;
        assert!(probe.poll(gpu, &preview, || 1.)?);
        let first = probe.diffuse_cube().cloned();
        // A fade filters now and then, and its last value counts.
        let mut cubes = vec![first];
        for frame in 0..60_u8 {
            let faded = f32::from(frame.min(30)) / 30.;
            probe.set_diffuse_filter([0.2 + 0.6 * faded, 0.5]);
            std::thread::sleep(Duration::from_millis(10));
            assert!(!probe.poll(gpu, &preview, || 1.)?);
            assert!(!probe.is_pending());
            let cube = probe.diffuse_cube().cloned();
            if cubes.last() != Some(&cube) {
                cubes.push(cube);
            }
        }
        // The fade takes at least 300 ms, and slow sleeps only add steps.
        assert!((3..10).contains(&cubes.len()), "{} cubes", cubes.len());
        Ok(())
    }

    #[test]
    #[ignore = "requires a local wgpu adapter"]
    fn a_capture_has_the_light_of_its_hour_and_fades_in_from_the_last_one() -> Result<()> {
        let instance = Instance::new(InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let gpu = (&device, &queue);
        let preview = PreviewRenderer::new(&device, &queue);
        let renderer = SceneRenderer::new(&device, &preview, CascadeSettings::default())?;
        let pixel = |[r, g, b]: [u8; 3]| PreparedTexture {
            size: [1, 1],
            row_pitch: 4,
            layout: PixelLayout::Rgba8,
            data: vec![r, g, b, 255],
        };
        let white = preview.upload_image(&device, &queue, &pixel([255; 3]));
        let materials = preview.bind_images([&white]);
        let mesh = preview.upload(&device, &quad(), &materials, &[Some(0); 2])?;
        let surfaces = [StaticBatch {
            mesh: &mesh,
            parts: None,
        }];
        let scene = SceneBatches {
            surfaces: &surfaces,
            objects: None,
        };
        let camera = CameraView::look_at([0., 0., 3.], [0.; 3], 1., [0.1, 100.])?;
        let light = SceneLight {
            toward_light: [0., 0., -1.],
            shadows: false,
            timestamps: false,
        };
        let mut probe = SceneProbe::new(&device, &preview, 16)?;
        let black = PreparedCube {
            faces: std::array::from_fn(|_| vec![pixel([0; 3])]),
        };
        probe.configure_exterior_diffuse([[0.; 3]; 2], black)?;
        probe.prepare_diffuse_fallback(gpu)?;
        probe.set_raw_capture_color(true);
        let mut capture = |sun, dome| {
            probe.set_capture_light(CaptureLight {
                dome,
                sun: Some(sun),
            });
            renderer.capture_probe(gpu, &preview, &mut probe, (&camera, 0.), &scene, light)?;
            device.poll(PollType::wait_indefinitely())?;
            assert!(probe.poll(gpu, &preview, || 1.)?);
            let last = probe.captures[1].as_ref().context("no capture")?;
            let brightest = last.pixels[4].iter().map(|pixel| pixel[0]).max();
            anyhow::Ok((brightest, probe.diffuse_cube().cloned()))
        };
        // The white quad has the color of the sun alone, no fixed ambient.
        let (evening, first) = capture([0.8, 0., 0.], [[0.4; 3]; 2])?;
        assert_eq!(evening, Some(204));
        let (night, second) = capture([0.2, 0., 0.], [[0.; 3]; 2])?;
        // The reflection in use, 0.4 and a little of the red, is its ambient.
        assert!((153..175).contains(&night.unwrap_or_default()), "{night:?}");
        assert_ne!(first, second);
        // Between two steps nothing is uploaded.
        let mut shown = Vec::new();
        for step in 0..100_u8 {
            probe.set_capture_blend(f32::from(step) / 1000.);
            assert!(!probe.poll(gpu, &preview, || 1.)?);
            let cube = probe.diffuse_cube().cloned();
            if shown.last() != Some(&cube) {
                shown.push(cube);
            }
        }
        assert_eq!(shown.len(), 7);
        // One for a later hour does not show in any frame before its weight.
        renderer.capture_probe(gpu, &preview, &mut probe, (&camera, 0.), &scene, light)?;
        device.poll(PollType::wait_indefinitely())?;
        assert!(probe.poll(gpu, &preview, || 0.)?);
        assert_eq!(probe.shown, Some(0));
        let cube = probe.diffuse_cube().cloned();
        probe.set_capture_blend(0.);
        assert!(!probe.poll(gpu, &preview, || 1.)?);
        assert_eq!(probe.diffuse_cube().cloned(), cube, "uploaded twice");
        Ok(())
    }

    #[test]
    #[ignore = "requires a local wgpu adapter"]
    fn a_capture_has_what_stands_in_the_sky() -> Result<()> {
        let instance = Instance::new(InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let gpu = (&device, &queue);
        let preview = PreviewRenderer::new(&device, &queue);
        let renderer = SceneRenderer::new(&device, &preview, CascadeSettings::default())?;
        let even = |rgba: [u8; 4]| {
            vec![PreparedTexture {
                size: [4, 4],
                row_pitch: 16,
                layout: PixelLayout::Rgba8,
                data: rgba.repeat(16),
            }]
        };
        let (black, white) = (even([0, 0, 0, 255]), even([255; 4]));
        let cube = |face: &Vec<PreparedTexture>| PreparedCube {
            faces: std::array::from_fn(|_| face.clone()),
        };
        renderer.upload_sky_material(
            gpu,
            &SkyMaterialSource {
                star_noise: &cube(&white),
                star_field: &white,
                moons: [&white; 8],
                moon_normals: &even([128, 128, 255, 255]),
                sun_halo: &white,
                moon_halo: &white,
                clouds: &white,
            },
        )?;
        let camera = CameraView::look_at([0., 0., 3.], [0.; 3], 1., [0.1, 100.])?;
        let scene = SceneBatches {
            surfaces: &[],
            objects: None,
        };
        // The color straight up, and that at the corner of the upper face.
        let capture = |bodies| -> Result<[[u8; 3]; 2]> {
            let gradient = SkyGradient::new([[0.1; 3]; 4], [0., 1., 0.001])?
                .with_world_dome([0.; 3], 0.)?
                .with_bodies(bodies)?;
            let mut probe = SceneProbe::new(&device, &preview, 16)?;
            probe.set_raw_capture_color(true);
            probe.configure_capture_sky(gradient, cube(&black));
            let light = SceneLight::default();
            renderer.capture_probe(gpu, &preview, &mut probe, (&camera, 0.), &scene, light)?;
            device.poll(PollType::wait_indefinitely())?;
            assert!(probe.poll(gpu, &preview, || 1.)?);
            let last = probe.captures[1].as_ref().context("no capture")?;
            Ok([8 * 16 + 8, 0].map(|at| {
                let [r, g, b, _] = last.pixels[2][at];
                [r, g, b]
            }))
        };
        // A reflected sky is darker, half as much again without its picture.
        let plain = SkyBodies::default();
        assert_eq!(capture(plain)?, [[10; 3]; 2]);
        let sun = SkyBodies {
            sizes: [0.6, 0., 0., 0.],
            sun: [1., 0., 0.],
            ..plain
        };
        let [middle, corner] = capture(sun)?;
        assert!(middle[0] > 200 && middle[1] == 10, "{middle:?}");
        assert_eq!(corner, [10; 3]);
        // 0.9 less 0.3 and the three channels of the sky, then over the sky.
        let stars = SkyBodies {
            stars: 0.9,
            ..plain
        };
        let [middle, _] = capture(stars)?;
        assert!((130..=134).contains(&middle[0]), "{middle:?}");
        let layer = SkyClouds {
            threshold: 0.5,
            sharpness: 0.5,
            tints: [[0., 0., 1.]; 5],
            ..Default::default()
        };
        let clouds = SkyBodies {
            clouds: Some([layer; 2]),
            ..plain
        };
        assert_eq!(capture(clouds)?, [[0, 0, 255]; 2]);
        Ok(())
    }

    #[test]
    #[ignore = "requires a local wgpu adapter"]
    fn a_capture_shows_the_outer_side_of_distant_walls() -> Result<()> {
        let mut descriptor = InstanceDescriptor::new_without_display_handle();
        if cfg!(windows) {
            descriptor.backends = Backends::DX12;
        }
        let instance = Instance::new(descriptor);
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let gpu = (&device, &queue);
        let preview = PreviewRenderer::new(&device, &queue);
        let renderer = SceneRenderer::new(&device, &preview, CascadeSettings::default())?;
        let [outer, inner] = [[200, 40, 40, 255], [40, 40, 200, 255]].map(|color| {
            let texel = PreparedTexture {
                size: [1, 1],
                row_pitch: 4,
                layout: PixelLayout::Rgba8,
                data: color.to_vec(),
            };
            preview.upload_baked_lot_image(&device, &queue, &texel)
        });
        // The side that looks away from the camera is drawn last.
        let mut quad = quad();
        quad.triangles.rotate_left(6);
        let images = preview.bind_images([&outer, &inner]);
        let mut quad = preview.upload(&device, &quad, &images, &[Some(0), Some(1)])?;
        quad.mark_as_baked_lot();
        let scene = SceneBatches {
            surfaces: &[StaticBatch {
                mesh: &quad,
                parts: None,
            }],
            objects: None,
        };
        let camera = CameraView::look_at([0., 0., 3.], [0.; 3], 1., [0.1, 100.])?;
        let mut probe = SceneProbe::new(&device, &preview, 16)?;
        probe.set_raw_capture_color(true);
        let light = SceneLight::default();
        renderer.capture_probe(gpu, &preview, &mut probe, (&camera, 0.), &scene, light)?;
        device.poll(PollType::wait_indefinitely())?;
        assert!(probe.poll(gpu, &preview, || 1.)?);
        let last = probe.captures[1].as_ref().context("no capture")?;
        let [red, _, blue, _] = last.pixels[4][8 * 16 + 8];
        assert!(red > blue, "{red} {blue}");
        Ok(())
    }

    #[test]
    fn two_captures_blend_byte_by_byte() {
        let cube = |byte: u8| PreparedCube {
            faces: std::array::from_fn(|_| {
                vec![PreparedTexture {
                    size: [1, 1],
                    row_pitch: 4,
                    layout: PixelLayout::Rgba8,
                    data: vec![byte, 0, 255, 255],
                }]
            }),
        };
        let mixed = |weight| blend(&cube(200), &cube(100), weight).faces[3][0].data[0];
        assert_eq!([0, 52, 128, 252].map(mixed), [199, 178, 149, 100]);
        assert_eq!(
            blend(&cube(1), &cube(2), 8).faces[0][0].data[1..],
            [0, 254, 254]
        );
    }

    #[test]
    #[ignore = "requires a local wgpu adapter"]
    fn a_capture_over_six_frames_is_the_one_made_at_once() -> Result<()> {
        let instance = Instance::new(InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let preview = PreviewRenderer::new(&device, &queue);
        let renderer = SceneRenderer::new(&device, &preview, CascadeSettings::default())?;
        let red = PreparedTexture {
            size: [1, 1],
            row_pitch: 4,
            layout: PixelLayout::Rgba8,
            data: vec![255, 0, 0, 255],
        };
        let materials = preview.bind_images([&preview.upload_image(&device, &queue, &red)]);
        let mut mesh = preview.upload(&device, &quad(), &materials, &[Some(0); 2])?;
        let camera = CameraView::look_at([0., 0., 3.], [0.; 3], 1., [0.1, 100.])?;
        let light = SceneLight {
            toward_light: [0., 0., -1.],
            shadows: false,
            timestamps: false,
        };
        let pixels = |probe: &mut SceneProbe| {
            device.poll(PollType::wait_indefinitely())?;
            let pixels = probe.read_faces()?;
            assert!(probe.poll((&device, &queue), &preview, || 1.)?);
            anyhow::Ok(pixels)
        };
        let [mut once, mut spread] = [(); 2].map(|()| SceneProbe::new(&device, &preview, 16));
        let (once, spread) = (once.as_mut().unwrap(), spread.as_mut().unwrap());
        {
            let surfaces = [StaticBatch {
                mesh: &mesh,
                parts: None,
            }];
            let scene = SceneBatches {
                surfaces: &surfaces,
                objects: None,
            };
            assert!(renderer.capture_probe(
                (&device, &queue),
                &preview,
                once,
                (&camera, 0.),
                &scene,
                light
            )?);
            let views = SceneProbe::views(&camera, 0.)?;
            for face in 0..FACE_COUNT {
                assert!(!spread.is_pending());
                renderer.capture_probe_face(
                    (&device, &queue),
                    &preview,
                    spread,
                    (&views, 0., face),
                    &scene,
                    light,
                )?;
            }
            assert!(spread.is_pending());
        }
        let expected = pixels(once)?;
        assert!(expected[4].iter().any(|pixel| pixel[0] > 100));
        assert!(pixels(spread)? == expected);

        // Equal parts of a room share one material.
        let map = preview.upload_lightmap(&device, &queue, [1, 1], &[[255; 4]])?;
        let part = |room| {
            Some(InteriorLightmapPart {
                shows: LightmapUse::Room,
                lightmap: 0,
                room: Some(room),
                ambient: [0.1; 3],
                uv_scale: 1.,
            })
        };
        let mut count = |rooms: [u32; 2]| {
            let parts = rooms.map(part);
            preview.set_mesh_interior_lightmaps(
                &device,
                &mut mesh,
                &[[0.; 2]; 4],
                &[&map],
                &parts,
            )?;
            let maps = mesh.interior_lightmaps.as_ref().context("no light maps")?;
            assert!(maps.parts.iter().all(Option::is_some));
            anyhow::Ok((maps.effects.len(), maps.parts[0] == maps.parts[1]))
        };
        assert_eq!(count([3, 3])?, (1, true));
        assert_eq!(count([3, 4])?, (2, false));
        Ok(())
    }
}
