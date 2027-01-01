//! A photo reuses the published lot without advancing its simulation.
use super::*;
use oh_render::preview::Instance;

pub struct PhotoView {
    pub eye: Vec3,
    pub target: Vec3,
    pub horizontal_fov: f32,
    pub level: Option<u32>,
}

impl OpenLot {
    /// Fit a saved-lot thumbnail without moving the interactive camera. The
    /// script supplies a world-space heading, the installed camera its tilt.
    pub fn thumbnail_camera(
        &self,
        size: [u32; 2],
        heading: [f32; 3],
        direction: [f32; 3],
        horizontal_fov: f32,
        scale: f32,
    ) -> Result<CameraView> {
        let [width, depth] = self.lot_extent;
        let mut minimum = f32::INFINITY;
        let mut maximum = f32::NEG_INFINITY;
        for height in
            self.levels
                .iter()
                .map(|level| level.elevation)
                .chain(self.structures.iter().flat_map(|(geometry, _)| {
                    geometry
                        .mesh()
                        .vertices
                        .iter()
                        .map(|vertex| vertex.position[1])
                }))
        {
            minimum = minimum.min(height);
            maximum = maximum.max(height);
        }
        if !minimum.is_finite() || !maximum.is_finite() {
            anyhow::bail!("no vertical extent for the saved lot");
        }
        let half = Vec3::new(width, maximum - minimum, depth) * 0.5;
        let center = Vec3::new(half.x, minimum + half.y, half.z);
        let mut forward = Vec3::from_array(direction);
        if let Some(back) = (-self.world_vector_to_lot(Vec3::from_array(heading))).try_normalize() {
            let right = Vec3::Y
                .cross(back)
                .try_normalize()
                .context("vertical lot heading")?;
            forward = right * forward.x + back.cross(right) * forward.y + back * forward.z;
        }
        let forward = forward
            .try_normalize()
            .context("empty lot camera direction")?;
        let distance = half.length() * scale / (horizontal_fov * 0.5).sin();
        self.start.project(
            center - forward * distance,
            center,
            distance,
            size,
            Some(horizontal_fov),
        )
    }

    /// Loaded instances, including those beyond the screen frustum.
    pub fn visit_photo_models(&self, visit: impl FnMut(Option<u64>, u32, Instance, &PreparedMesh)) {
        self.objects.visit_models(visit);
    }

    /// Read the palette associated with the current skinned vertex stream.
    pub fn photo_character(&self, id: u32) -> Option<&CharacterFrame> {
        self.characters.get(&id).filter(|(_, visible)| *visible)?;
        self.scene.character(id)
    }

    /// The water level is tested in world space, the pose in lot space.
    pub fn photo_waterline(&self) -> Option<f32> {
        let y = self.sea.as_ref()?.surface_y;
        (y + self.world_origin?[1] > 0.).then_some(y)
    }

    /// Projection shared by the scene and the photograph's privacy layer.
    pub fn photo_camera(&self, view: &PhotoView) -> Result<CameraView> {
        self.start.project(
            view.eye,
            view.target,
            view.eye.distance(view.target),
            [4, 3],
            Some(view.horizontal_fov),
        )
    }

    /// Keep the camera's four-to-three projection when writing square storage.
    pub fn draw_photo(
        &mut self,
        gpu: (&wgpu::Device, &wgpu::Queue),
        preview: &PreviewRenderer,
        renderer: &SceneRenderer,
        target: &RenderTarget,
        view: &PhotoView,
    ) -> Result<()> {
        let camera = self.weather_camera(self.photo_camera(view)?)?;
        let mut light = SceneLight::default();
        if let Some(toward) = self.toward_light() {
            light.toward_light = toward;
        }
        let options = LotFrameOptions {
            view: view
                .level
                .map_or(BuildingView::Exterior, BuildingView::Cutaway),
            roofs: RoofVisibility::ExteriorOnly,
            light,
        };
        // Preserve the pending cursor and the live camera's texture leases,
        // LOD decisions and cutaway focus even if the photo cannot be drawn.
        let objects = self.objects.clone();
        let picking = std::mem::take(&mut self.picking);
        let wall = self.wall_cutaway_focus.replace(view.target.to_array());
        let result = self.draw_view(
            gpu,
            preview,
            renderer,
            target,
            &camera,
            (&options, ScenePass::Photograph),
        );
        self.wall_cutaway_focus = wall;
        self.picking = picking;
        self.objects = objects;
        result.map(|_| ())
    }

    /// Draws the lot as one opened only for its picture would show it: no
    /// Sims, no weather and no cutaway. The view of the player keeps its
    /// state. Waits until everything in the picture is loaded.
    pub fn draw_snapshot(
        &mut self,
        gpu: (&wgpu::Device, &wgpu::Queue),
        preview: &PreviewRenderer,
        renderer: &SceneRenderer,
        target: &RenderTarget,
        camera: &CameraView,
        options: &LotFrameOptions,
    ) -> Result<()> {
        let objects = self.objects.clone();
        let picking = std::mem::take(&mut self.picking);
        let characters = std::mem::take(&mut self.characters);
        let weather = std::mem::take(&mut self.weather);
        let wall = self.wall_cutaway_focus.take();
        self.objects.show_for_picture();
        let mut wait = PictureWait::new(Instant::now());
        let result = (|| loop {
            if !self.interior_lightmaps_ready() {
                self.advance_lot_lighting(camera, options)?;
                self.refresh_interior_lightmaps(gpu, preview)?;
            }
            let pass = (options, ScenePass::Photograph);
            let (status, _) = self.draw_view(gpu, preview, renderer, target, camera, pass)?;
            if wait.is_over(&status, self.interior_lightmaps_ready(), Instant::now())? {
                return Ok(());
            }
            gpu.0.poll(wgpu::PollType::wait_indefinitely())?;
        })();
        self.wall_cutaway_focus = wall;
        self.weather = weather;
        self.characters = characters;
        self.picking = picking;
        self.objects = objects;
        result
    }
}

const SNAPSHOT_DEADLINE: Duration = Duration::from_secs(60);
/// Our own limit: how long the original waits for memory is unknown.
const MEMORY_DEADLINE: Duration = Duration::from_secs(2);

/// Decides which frame of a lot becomes its picture.
pub struct PictureWait {
    start: Instant,
    /// When everything but the objects without memory was drawn.
    memory: Option<Instant>,
}

impl PictureWait {
    pub fn new(start: Instant) -> Self {
        Self {
            start,
            memory: None,
        }
    }

    /// Whether the frame drawn last is the picture. An object that found no
    /// room in the memory holds it up for a short time only, a missing one never.
    pub fn is_over(&mut self, status: &LotFrameStatus, lit: bool, now: Instant) -> Result<bool> {
        if status.settled() && lit {
            if status.waiting_for_memory == 0 {
                return Ok(true);
            }
            self.memory.get_or_insert(now);
        }
        if let Some(since) = self.memory {
            // From here on the picture can be taken: it must not fail any more.
            let over = now.duration_since(since) >= MEMORY_DEADLINE;
            if over {
                eprintln!(
                    "lot thumbnail: {} objects still wait for memory and {} still load after {} s, the picture is taken without them",
                    status.waiting_for_memory,
                    status.loading,
                    MEMORY_DEADLINE.as_secs()
                );
            }
            return Ok(over);
        }
        ensure!(
            now.duration_since(self.start) < SNAPSHOT_DEADLINE,
            "lot thumbnail asset deadline exceeded"
        );
        Ok(false)
    }
}

#[test]
fn a_distant_photo_preserves_the_terrain_shadow_anchor_for_the_next_live_frame() -> Result<()> {
    let live = ScenePass::Live(None);
    let mut shadow = WorldTerrainShadow {
        camera: TerrainShadowCamera::default(),
        resolution: 64,
    };
    let mut projection = |pass: &ScenePass<'_>, x: f32| -> Result<_> {
        let view = CameraView::look_at([x, 3., 5.], [x, 0., 0.], 1., [0.1, 100.])?;
        let frame = pass
            .terrain_shadow(&mut shadow, &view, SceneLight::default().toward_light)
            .context("invalid terrain shadow projection")?;
        Ok(frame.projection)
    };
    let original = projection(&live, 0.)?;
    assert_ne!(projection(&ScenePass::Photograph, 20.)?, original);
    assert_eq!(projection(&live, 0.5)?, original);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_assets::{AssetState, Handle, LoadedAsset};

    #[test]
    fn a_picture_waits_shortly_for_memory_and_never_for_a_missing_model() -> Result<()> {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs_f32(seconds);
        let missing = LotFrameStatus {
            detail_load_failures: 1,
            ..Default::default()
        };
        assert!(PictureWait::new(start).is_over(&missing, true, start)?);

        let loading = LotFrameStatus {
            loading: 1,
            ..Default::default()
        };
        let refused = LotFrameStatus {
            waiting_for_memory: 1,
            ..Default::default()
        };
        // Room was found: the picture comes as soon as the object is drawn.
        let mut wait = PictureWait::new(start);
        assert!(!wait.is_over(&refused, false, at(1.))?);
        assert!(!wait.is_over(&refused, true, at(10.))?);
        assert!(!wait.is_over(&loading, true, at(10.5))?);
        assert!(wait.is_over(&missing, true, at(11.))?);

        // No room in time: the picture comes without the object, not an error,
        // even if the first wait was long or the object began to load.
        for late in [&refused, &loading] {
            let mut wait = PictureWait::new(start);
            assert!(!wait.is_over(&refused, true, at(59.))?);
            assert!(!wait.is_over(late, true, at(60.5))?);
            assert!(wait.is_over(late, true, at(61.))?);
        }
        let mut wait = PictureWait::new(start);
        assert!(!wait.is_over(&loading, true, at(59.))?);
        assert!(wait.is_over(&loading, true, at(60.)).is_err());
        Ok(())
    }

    /// Takes nearly the whole memory of a lot.
    struct Filler;

    #[test]
    #[ignore = "requires a local wgpu adapter"]
    fn a_picture_shows_the_objects_that_waited_for_memory() -> Result<()> {
        const LIMIT: usize = 32 << 20;
        const SIZE: [u32; 2] = [192, 128];
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        if cfg!(windows) {
            descriptor.backends = wgpu::Backends::DX12;
        }
        let instance = wgpu::Instance::new(descriptor);
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let gpu = (&device, &queue);
        let preview = PreviewRenderer::new(&device, &queue);
        let renderer = SceneRenderer::new(&device, &preview, Default::default())?;
        // Takes the picture after `fill` had its turn with the memory.
        let picture = |fill: &dyn Fn(Handle<Filler>)| -> Result<(Vec<u8>, Duration)> {
            let mut lot = open_lot(demo::PRESET, &[], 0, LIMIT, gpu, &preview)?;
            lot.assets
                .register(|_, _| Ok(LoadedAsset::new(Filler, LIMIT - 64)))?;
            let filler = lot.assets.load::<Filler>(Tgi {
                type_id: 0,
                group: 0,
                instance: 0,
            });
            while matches!(filler.state(), AssetState::Loading) {
                std::thread::yield_now();
            }
            ensure!(matches!(filler.state(), AssetState::Ready(_)), "no filler");
            fill(filler);
            let target = RenderTarget::new(&device, SIZE);
            let camera = lot.start.view(SIZE)?;
            let options = LotFrameOptions {
                view: BuildingView::Exterior,
                roofs: RoofVisibility::Hidden,
                light: SceneLight::default(),
            };
            let start = Instant::now();
            lot.draw_snapshot(gpu, &preview, &renderer, &target, &camera, &options)?;
            let elapsed = start.elapsed();

            let pixels = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("lot picture readback"),
                size: (4 * SIZE[0] * SIZE[1]).into(),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut encoder = device.create_command_encoder(&Default::default());
            encoder.copy_texture_to_buffer(
                target.color.texture().as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &pixels,
                    layout: wgpu::TexelCopyBufferLayout {
                        bytes_per_row: Some(4 * SIZE[0]),
                        ..Default::default()
                    },
                },
                target.color.texture().size(),
            );
            encoder.map_buffer_on_submit(&pixels, wgpu::MapMode::Read, .., |read| read.unwrap());
            queue.submit([encoder.finish()]);
            device.poll(wgpu::PollType::wait_indefinitely())?;
            let pixels = pixels.slice(..).get_mapped_range()?.to_vec();
            Ok((pixels, elapsed))
        };

        // The demo always misses one model: that alone holds nothing up.
        let (whole, elapsed) = picture(&drop)?;
        assert!(elapsed < MEMORY_DEADLINE, "{elapsed:?}");
        let (freed, freed_after) = picture(&|filler| {
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(300));
                drop(filler);
            });
        })?;
        let held = std::cell::RefCell::new(None);
        let (full, full_after) = picture(&|filler| *held.borrow_mut() = Some(filler))?;
        eprintln!("whole {elapsed:?}, freed {freed_after:?}, full {full_after:?}");
        assert!(full_after >= MEMORY_DEADLINE, "{full_after:?}");
        assert!(full != whole, "the full memory changed nothing");
        assert!(freed == whole, "an object is absent from the picture");
        Ok(())
    }
}
