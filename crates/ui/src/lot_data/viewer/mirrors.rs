//! Which mirrors of a lot are behind walls and other things. They show only the
//! environment probe, which nobody sees, and cost no second drawing.
use oh_render::preview::{GlassSight, MirrorGlass};

use super::*;

/// The building view, the roofs and whether the room of Create a Sim is shown.
type Shown = (BuildingView, RoofVisibility, bool);

/// What the GPU has told about the glass that faces the camera. An answer is a
/// picture or two old. Glass without one counts as seen.
#[derive(Default)]
pub(super) struct GlassWatch {
    shown: Option<Shown>,
    hidden: Vec<MirrorGlass>,
    /// The question on its way, and the camera that it was asked for.
    asked: Option<(GlassSight, Pose)>,
    answered: Option<Pose>,
}

/// The eye and the direction of a camera.
type Pose = [[f32; 3]; 2];

fn pose(camera: &CameraView) -> Pose {
    [camera.eye(), camera.direction()]
}

impl GlassWatch {
    /// The glass that the last answer has not found in the picture.
    pub fn hidden(&mut self, device: &wgpu::Device, shown: Shown) -> &[MirrorGlass] {
        // The walls or the whole room have changed at once.
        if self.shown != Some(shown) {
            *self = Self {
                shown: Some(shown),
                ..Self::default()
            };
        }
        if let Some((sight, pose)) = self.asked.take() {
            // A lost device is found by the next drawing.
            let _ = device.poll(wgpu::PollType::Poll);
            match sight.hidden() {
                Some(hidden) => {
                    self.hidden = hidden;
                    self.answered = Some(pose);
                }
                None => self.asked = Some((sight, pose)),
            }
        }
        &self.hidden
    }

    /// The question for a picture with this glass, unless one is on its way.
    /// Glass that has left the picture is forgotten.
    pub fn ask(&mut self, device: &wgpu::Device, glass: Vec<MirrorGlass>) -> Option<GlassSight> {
        self.hidden.retain(|hidden| glass.contains(hidden));
        if glass.is_empty() {
            self.answered = None;
        }
        (self.asked.is_none())
            .then(|| GlassSight::new(device, glass))
            .flatten()
    }

    /// Keeps the question of a picture that has been drawn.
    pub fn asked(&mut self, sight: Option<GlassSight>, camera: &CameraView) {
        if let Some(sight) = sight.filter(GlassSight::is_asked) {
            self.asked = Some((sight, pose(camera)));
        }
    }

    /// When to draw again for an answer that this camera still waits for.
    pub fn redraw(&self, camera: &CameraView) -> Option<Duration> {
        (self.asked.is_some() && self.answered != Some(pose(camera)))
            .then_some(Duration::from_millis(16))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The demo lot with one mirror, whose glass looks along positive X at the
    /// solid end of the eastern wall.
    fn lot_with_a_mirror(
        gpu: (&wgpu::Device, &wgpu::Queue),
        preview: &PreviewRenderer,
    ) -> Result<OpenLot> {
        let mut lot = open_lot(demo::PRESET, &[], 0, 32 << 20, gpu, preview)?;
        let mut spec = demo::courtyard();
        spec.objects.truncate(1);
        let mirror = &mut spec.objects[0];
        mirror.position = [8., 1., 12.3];
        mirror.yaw = std::f32::consts::FRAC_PI_2;
        mirror.scale = 1.;
        mirror.room = Some(1);
        let mut assets = AssetServer::new(Vfs::new(Vec::new())?, 1, 1 << 20)?;
        assets.register(|_, key| {
            let mut lods = demo::model(key)?.context("the demo has this model")?;
            for lod in &mut lods {
                lod.colors.iter_mut().for_each(Vec::clear);
                let quad = [[-0.4, 0.], [0.4, 0.], [0.4, 1.], [-0.4, 1.]];
                lod.mesh.vertices = quad
                    .map(|[x, y]| oh_render::preview::Vertex {
                        position: [x, y, 0.],
                        normal: [0., 0., 1.],
                        uv: [0.; 2],
                    })
                    .to_vec();
                lod.mesh.triangles = vec![0, 1, 2, 0, 2, 3];
                lod.mesh.parts.fill(0..0);
                lod.mesh.parts[0] = 0..6;
                lod.mirror_parts = vec![0];
            }
            Ok(oh_assets::LoadedAsset::new(
                objects::ObjectModel {
                    lods,
                    radius: 1.,
                    fade: None,
                },
                1,
            ))
        })?;
        lot.assets = assets;
        lot.objects = LotObjects::new(&spec, 32.)?;
        // Glass without a probe is not drawn.
        let blue = oh_render::preview::PreparedTexture {
            size: [1; 2],
            row_pitch: 4,
            layout: oh_render::preview::PixelLayout::Rgba8,
            data: vec![0, 0, 255, 255],
        };
        let cube = oh_render::preview::PreparedCube {
            faces: std::array::from_fn(|_| vec![blue.clone()]),
        };
        let probe = preview.upload_cube(gpu.0, gpu.1, &cube)?;
        lot.object_gpu.set_reflection_probe(probe, 24)?;
        Ok(lot)
    }

    /// A fire burns behind the camera that looks at the glass.
    #[test]
    #[ignore = "requires a local wgpu adapter"]
    fn a_mirror_shows_the_particles_behind_the_camera() -> Result<()> {
        use oh_render::preview::{
            ParticleBlend, ParticlePass, ParticleSprite, PixelLayout, PreparedTexture,
        };
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        // `WGPU_BACKEND` chooses the driver path, as in the game.
        descriptor.backends = wgpu::Backends::from_env().unwrap_or(descriptor.backends);
        let instance = wgpu::Instance::new(descriptor);
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let check = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let preview = PreviewRenderer::new(&device, &queue);
        let renderer = SceneRenderer::new(&device, &preview, Default::default())?;
        let target = RenderTarget::new(&device, [64; 2]);
        let gpu = (&device, &queue);
        let mut lot = lot_with_a_mirror(gpu, &preview)?;
        let camera = CameraView::look_at([10., 1.5, 12.3], [8., 1.5, 12.3], 1., [0.1, 60.])?;
        let options = LotFrameOptions {
            view: BuildingView::Exterior,
            roofs: RoofVisibility::Always,
            light: SceneLight::default(),
        };
        let key = (0, 0, 1);
        let image = PreparedTexture {
            size: [1; 2],
            row_pitch: 4,
            layout: PixelLayout::Rgba8,
            data: vec![255; 4],
        };
        let images = std::collections::BTreeMap::from([(key, image)]);
        let mut particles = ParticlePass::new(&device);
        // The middle of the picture, where the glass is.
        let mut draw = |reflected| -> Result<(usize, [u8; 4])> {
            let sprite = ParticleSprite {
                reflected,
                key,
                batch_id: -1,
                position: [11., 1.5, 12.3],
                size: [1.; 2],
                rotation: 0.,
                velocity_basis: None,
                uv: [0., 0., 1., 1.],
                color: [1., 0., 1., 1.],
                light: None,
                blend: ParticleBlend::Alpha,
                ribbon: None,
            };
            let sprites = vec![sprite];
            particles.prepare(&device, &queue, &camera, &sprites, &images)?;
            particles.keep_for_mirrors(sprites);
            let (status, _) = lot.draw_with_particles(
                gpu,
                &preview,
                &renderer,
                &target,
                &camera,
                (&options, Some(&particles)),
            )?;
            Ok((status.reflections_drawn, middle_pixel(gpu, &target)?))
        };
        let start = Instant::now();
        while draw(false)?.0 == 0 {
            ensure!(
                start.elapsed() < Duration::from_secs(10),
                "the mirror never loaded"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        let (_, without) = draw(false)?;
        let (drawn, with) = draw(true)?;
        if let Some(error) = pollster::block_on(check.pop()) {
            anyhow::bail!("{error}");
        }
        assert_eq!(drawn, 1);
        assert!(without[1] > 20, "{without:?}");
        assert!(with[0] > 200 && with[1] < 5 && with[2] > 200, "{with:?}");
        Ok(())
    }

    fn middle_pixel(
        (device, queue): (&wgpu::Device, &wgpu::Queue),
        target: &RenderTarget,
    ) -> Result<[u8; 4]> {
        let pixel = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 4,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut source = target.color.texture().as_image_copy();
        (source.origin.x, source.origin.y) = (target.size[0] / 2, target.size[1] / 2);
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            source,
            wgpu::TexelCopyBufferInfo {
                buffer: &pixel,
                layout: Default::default(),
            },
            wgpu::Extent3d::default(),
        );
        encoder.map_buffer_on_submit(&pixel, wgpu::MapMode::Read, .., |mapped| mapped.unwrap());
        queue.submit([encoder.finish()]);
        device.poll(wgpu::PollType::wait_indefinitely())?;
        let bytes = pixel.slice(..).get_mapped_range()?;
        Ok(*bytes.first_chunk().context("one pixel")?)
    }

    /// A mirror hangs in a room whose wall stands between it and the garden. It
    /// costs a second drawing only while the camera sees its glass.
    #[test]
    #[ignore = "requires a local wgpu adapter"]
    fn a_mirror_behind_a_wall_costs_no_second_drawing() -> Result<()> {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        // `WGPU_BACKEND` chooses the driver path, as in the game.
        descriptor.backends = wgpu::Backends::from_env().unwrap_or(descriptor.backends);
        let instance = wgpu::Instance::new(descriptor);
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let check = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let preview = PreviewRenderer::new(&device, &queue);
        let renderer = SceneRenderer::new(&device, &preview, Default::default())?;
        let target = RenderTarget::new(&device, [96, 64]);
        let gpu = (&device, &queue);
        let mut lot = lot_with_a_mirror(gpu, &preview)?;

        let from = |x| CameraView::look_at([x, 1.6, 12.3], [8., 1.6, 12.3], 1.5, [0.1, 60.]);
        let (garden, room) = (from(20.)?, from(14.)?);
        // The answer of the GPU comes a picture or two later.
        let mut draw = |camera: &CameraView, view, times| -> Result<usize> {
            let options = LotFrameOptions {
                view,
                roofs: RoofVisibility::Always,
                light: SceneLight::default(),
            };
            let mut drawn = 0;
            for _ in 0..times {
                let (status, _) = lot.draw(gpu, &preview, &renderer, &target, camera, &options)?;
                device.poll(wgpu::PollType::wait_indefinitely())?;
                drawn = status.reflections_drawn;
            }
            Ok(drawn)
        };
        let closed = BuildingView::Exterior;
        let start = Instant::now();
        // Nothing is known about glass that has just come into the picture.
        while draw(&garden, closed, 1)? == 0 {
            ensure!(
                start.elapsed() < Duration::from_secs(10),
                "the mirror never loaded"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(draw(&garden, closed, 4)?, 0, "behind the wall");
        assert_eq!(draw(&room, closed, 4)?, 1, "in the room");
        assert_eq!(draw(&garden, closed, 4)?, 0, "behind the wall again");
        // The wall goes down, and the very next picture has the mirror.
        let opened = BuildingView::WallsDown(1);
        assert_eq!(draw(&garden, opened, 1)?, 1, "over the lowered wall");
        assert_eq!(draw(&garden, opened, 4)?, 1, "over the lowered wall");
        if let Some(error) = pollster::block_on(check.pop()) {
            anyhow::bail!("{error}");
        }
        Ok(())
    }
}
