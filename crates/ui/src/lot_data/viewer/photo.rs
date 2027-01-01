//! A photo reuses the published lot without advancing its simulation.
use super::*;
use oh_render::preview::Instance;

#[derive(Clone)]
pub struct PhotoView {
    pub eye: Vec3,
    pub target: Vec3,
    pub horizontal_fov: f32,
    pub level: Option<u32>,
}

/// Everything one try of a photo asked for. A request nobody holds leaves the
/// queue unread, so whoever draws the photo again keeps this until then.
pub struct PhotoLeases(#[allow(dead_code)] LotObjects);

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
    /// The status tells what the picture still lacks. Another try gets it only
    /// if the leases of this one live until then.
    pub fn draw_photo(
        &mut self,
        gpu: (&wgpu::Device, &wgpu::Queue),
        preview: &PreviewRenderer,
        renderer: &SceneRenderer,
        target: &RenderTarget,
        view: &PhotoView,
    ) -> Result<(LotFrameStatus, PhotoLeases)> {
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
        let leases = PhotoLeases(std::mem::replace(&mut self.objects, objects));
        result.map(|(status, _)| (status, leases))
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
    /// The log has the objects that did not come in time.
    reported: bool,
}

impl PictureWait {
    pub fn new(start: Instant) -> Self {
        Self {
            start,
            memory: None,
            reported: false,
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
            if over && !std::mem::replace(&mut self.reported, true) {
                eprintln!(
                    "lot picture: {} objects still wait for memory and {} still load after {} s, it is taken without them",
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

/// Whether the next face of a reflection is not drawn yet: an object still
/// loads, or it found no room in the memory and [`PictureWait`] gives it time.
pub(super) fn probe_waits(
    wait: &mut Option<PictureWait>,
    objects: &BTreeMap<u32, ObjectStatus>,
    now: Instant,
) -> Result<bool> {
    let count = |kind: fn(&ObjectStatus) -> bool| objects.values().filter(|&s| kind(s)).count();
    if count(|state| matches!(state, ObjectStatus::Loading)) > 0 {
        // A capture has no deadline for these, unlike the picture of a lot.
        return Ok(true);
    }
    let status = LotFrameStatus {
        waiting_for_memory: count(|state| matches!(state, ObjectStatus::Waiting(_))),
        ..Default::default()
    };
    if status.waiting_for_memory == 0 {
        return Ok(false);
    }
    let wait = wait.get_or_insert_with(|| PictureWait::new(now));
    Ok(!wait.is_over(&status, true, now)?)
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

    #[test]
    fn a_reflection_waits_once_for_memory_and_as_long_as_it_takes_for_loading() -> Result<()> {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs_f32(seconds);
        let objects = |states: &[ObjectStatus]| (0..).zip(states.iter().cloned()).collect();
        let refused = objects(&[ObjectStatus::Ready, ObjectStatus::Waiting("full".into())]);
        let loading = objects(&[ObjectStatus::Loading, ObjectStatus::Waiting("full".into())]);
        let missing = objects(&[ObjectStatus::Hidden, ObjectStatus::Missing("none".into())]);

        let mut wait = None;
        assert!(!probe_waits(&mut wait, &missing, start)?);
        assert!(probe_waits(&mut wait, &loading, start)?);
        assert!(probe_waits(&mut wait, &loading, at(100.))?);
        assert!(wait.is_none());
        assert!(probe_waits(&mut wait, &refused, at(100.))?);
        // Room was found.
        assert!(!probe_waits(&mut wait, &missing, at(101.))?);
        assert!(probe_waits(&mut wait, &refused, at(101.9))?);
        // No room in time: this face and the next ones are drawn.
        for after in [102., 102.1] {
            assert!(!probe_waits(&mut wait, &refused, at(after))?);
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires a local wgpu adapter"]
    fn a_reflection_shows_the_objects_that_waited_for_memory() -> Result<()> {
        const LIMIT: usize = 32 << 20;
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
        for freed in [true, false] {
            let mut lot = open_lot(demo::PRESET, &[], 0, LIMIT, gpu, &preview)?;
            // The demo has no world, so it gets its reflection here.
            lot.exterior_probe = Some(ExteriorProbe {
                target: SceneProbe::new(&device, &preview, 64)?,
                objects: LotObjects::new(&demo::courtyard(), 32.)?,
                requested_at: None,
                capture: None,
                wait: None,
                clock: None,
            });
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
            let mut filler = Some(filler);
            let target = RenderTarget::new(&device, [192, 128]);
            let camera = lot.start.view([192, 128])?;
            let options = LotFrameOptions {
                view: BuildingView::Exterior,
                roofs: RoofVisibility::Hidden,
                light: SceneLight::default(),
            };
            let start = Instant::now();
            let mut waited = None;
            let mut last = LotFrameStatus::default();
            loop {
                let probe = lot.exterior_probe.as_ref().context("no reflection")?;
                if probe.requested_at.is_some() {
                    break;
                }
                if let Some(wait) = &probe.wait {
                    waited.get_or_insert(wait.start);
                    if freed {
                        filler = None;
                    }
                }
                ensure!(start.elapsed().as_secs() < 30, "no capture began");
                (last, _) = lot.draw(gpu, &preview, &renderer, &target, &camera, &options)?;
                device.poll(wgpu::PollType::wait_indefinitely())?;
            }
            let waited = waited.context("the reflection did not wait")?.elapsed();
            eprintln!(
                "freed {freed}: {waited:?}, {} without memory",
                last.waiting_for_memory
            );
            assert_eq!(waited < MEMORY_DEADLINE, freed, "{waited:?}");
            assert_eq!(last.waiting_for_memory == 0, freed);
            drop(filler);
        }
        Ok(())
    }

    fn read_back(
        (device, queue): (&wgpu::Device, &wgpu::Queue),
        target: &RenderTarget,
        size: [u32; 2],
    ) -> Result<Vec<u8>> {
        let pixels = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("lot picture readback"),
            size: (4 * size[0] * size[1]).into(),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            target.color.texture().as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &pixels,
                layout: wgpu::TexelCopyBufferLayout {
                    bytes_per_row: Some(4 * size[0]),
                    ..Default::default()
                },
            },
            target.color.texture().size(),
        );
        encoder.map_buffer_on_submit(&pixels, wgpu::MapMode::Read, .., |read| read.unwrap());
        queue.submit([encoder.finish()]);
        device.poll(wgpu::PollType::wait_indefinitely())?;
        Ok(pixels.slice(..).get_mapped_range()?.to_vec())
    }

    /// Keeps a worker busy.
    struct Busy;

    #[test]
    #[ignore = "requires a local wgpu adapter"]
    fn a_photo_gets_what_only_its_camera_needs_while_its_leases_live() -> Result<()> {
        const SIZE: [u32; 2] = [256; 2];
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
        let mut lot = open_lot(demo::PRESET, &[], 0, 256 << 20, gpu, &preview)?;
        let target = RenderTarget::new(&device, SIZE);

        // The player looks away from the house until every model is there.
        let away = CameraView::look_at([12., 2., 60.], [12., 2., 90.], 1., [0.1, 200.])?;
        let options = LotFrameOptions {
            view: BuildingView::Exterior,
            roofs: RoofVisibility::ExteriorOnly,
            light: SceneLight::default(),
        };
        let start = Instant::now();
        while !lot
            .draw(gpu, &preview, &renderer, &target, &away, &options)?
            .0
            .settled()
        {
            ensure!(start.elapsed().as_secs() < 30, "the lot does not settle");
        }

        // Now every worker is busy, so what the photo asks for stays queued.
        let gate = Arc::new(std::sync::Mutex::new(()));
        let held = gate.lock().unwrap();
        let decoder = Arc::clone(&gate);
        lot.assets.register(move |_, _| {
            drop(decoder.lock().unwrap());
            Ok(LoadedAsset::new(Busy, 1))
        })?;
        let busy: Vec<_> = (0..256)
            .map(|instance| {
                lot.assets.load::<Busy>(Tgi {
                    type_id: 0,
                    group: 0,
                    instance,
                })
            })
            .collect();
        std::thread::sleep(Duration::from_millis(200));
        let before = lot.assets.metrics().pending;
        let view = PhotoView {
            eye: Vec3::new(12., 7., 27.),
            target: Vec3::new(12., 1., 11.),
            horizontal_fov: 1.,
            level: None,
        };
        let (status, leases) = lot.draw_photo(gpu, &preview, &renderer, &target, &view)?;
        assert!(!status.settled());
        let first = read_back(gpu, &target, SIZE)?;
        assert!(lot.assets.metrics().pending > before);
        drop(leases);
        assert_eq!(lot.assets.metrics().pending, before, "nobody asks any more");

        let (_, mut leases) = lot.draw_photo(gpu, &preview, &renderer, &target, &view)?;
        drop((held, busy));
        let start = Instant::now();
        loop {
            let (status, next) = lot.draw_photo(gpu, &preview, &renderer, &target, &view)?;
            drop(std::mem::replace(&mut leases, next));
            if status.settled() {
                break;
            }
            ensure!(start.elapsed().as_secs() < 30, "the photo does not settle");
        }
        drop(leases);
        let last = read_back(gpu, &target, SIZE)?;
        assert!(first != last, "the first try lacked nothing");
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

            let pixels = read_back(gpu, &target, SIZE)?;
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
