//! Render lot snapshots on the saved scene's GPU. A lot that the viewport
//! holds is drawn from there. For any other lot one temporary OpenLot is shared
//! by the sizes and views of a request.
use super::*;
use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};
use oh_dbpf::Tgi;
use oh_render::preview::CameraView;
use oh_scriptcore::lot_thumbnail_frame::{
    LotThumbnailV1, SetLotThumbnailProducerV1, SET_LOT_THUMBNAIL_PRODUCER_V1,
};
use oh_ui::lot_data::viewer::open_lot_until;
use std::time::{Duration, Instant};

pub(super) struct Registration(SetLotThumbnailProducerV1);
impl Registration {
    pub(super) fn attach(library: &libloading::Library) -> Result<Self> {
        // SAFETY: SavedSceneBinding keeps the DLL loaded through this guard.
        let set =
            *unsafe { library.get::<SetLotThumbnailProducerV1>(SET_LOT_THUMBNAIL_PRODUCER_V1) }
                .context("find lot thumbnail registration")?;
        ensure!(
            set(Some(produce)) == 1,
            "lot thumbnail producer already attached"
        );
        Ok(Self(set))
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        (self.0)(None);
    }
}

fn submit(frame: LotThumbnailV1) -> Result<Vec<u8>> {
    let [width, height] = frame.extent;
    ensure!(
        (1..=512).contains(&width)
            && (1..=512).contains(&height)
            && frame.view.into_iter().all(f32::is_finite),
        "invalid lot thumbnail frame"
    );
    let sender = REQUESTS
        .lock()
        .ok()
        .and_then(|active| active.as_ref().map(|r| r.sender.clone()))
        .context("saved renderer unavailable for a lot thumbnail")?;
    let (reply, receive) = mpsc::channel();
    sender
        .send(SceneRequest::LotThumbnail(frame, reply).patient())
        .context("submit lot thumbnail")?;
    let pixels = receive.recv().context("receive lot thumbnail")??;
    ensure!(
        pixels.len() == (width * height * 4) as usize,
        "lot thumbnail size mismatch"
    );
    let mut output = Vec::new();
    PngEncoder::new(&mut output).write_image(&pixels, width, height, ExtendedColorType::Rgba8)?;
    Ok(output)
}

/// # Safety
/// Input names one readable frame. The caller owns a separate writable PNG
/// buffer of at least capacity bytes until the callback returns.
unsafe extern "system" fn produce(
    input: *const LotThumbnailV1,
    png: *mut u8,
    capacity: usize,
) -> usize {
    if input.is_null() || png.is_null() {
        return 0;
    }
    // SAFETY: Copy the request before dispatch. No borrowed pointers cross threads.
    let frame = unsafe { input.read_unaligned() };
    match catch_unwind(AssertUnwindSafe(|| submit(frame))) {
        Ok(Ok(bytes)) if bytes.len() <= capacity => {
            // SAFETY: The output belongs to the caller, separate from the encoded image.
            unsafe { png.copy_from_nonoverlapping(bytes.as_ptr(), bytes.len()) };
            bytes.len()
        }
        Ok(Err(error)) => {
            let _ = writeln!(io::stderr().lock(), "Lot thumbnail failed: {error:#}");
            0
        }
        _ => 0,
    }
}

struct Camera {
    direction: [f32; 3],
    fov: f32,
    scale: f32,
}

impl Camera {
    fn installed(lot: &OpenLot) -> Result<Self> {
        let resource = Tgi {
            type_id: 0x1f88_6ead,
            group: 0,
            instance: 0xfc32_fec8_a22c_d8ed,
        };
        let vfs = lot.asset_vfs();
        let handle = vfs
            .get(&resource)
            .context("installed thumbnail cameras missing")?;
        Self::parse(&vfs.read(&handle)?)
    }

    fn parse(bytes: &[u8]) -> Result<Self> {
        let mut active = false;
        let mut fitted = false;
        let mut direction = None;
        let mut fov = None;
        let mut scale = 1f32;
        for line in std::str::from_utf8(bytes)?
            .trim_start_matches('\u{feff}')
            .lines()
        {
            let line = line.split(';').next().unwrap_or_default().trim();
            if let Some(name) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                active = name.trim().eq_ignore_ascii_case("DefaultLot");
                continue;
            }
            if !active {
                continue;
            }
            let Some((name, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            match name.trim().to_ascii_lowercase().as_str() {
                "type" => ensure!(
                    value.eq_ignore_ascii_case("perspective"),
                    "unsupported lot projection"
                ),
                "positionfromscale" => fitted = value.eq_ignore_ascii_case("true"),
                "scalemodifier" => scale = value.parse()?,
                "fov" => fov = Some(value.parse::<f32>()?.to_radians()),
                "view" => {
                    let mut fields = value
                        .strip_prefix('(')
                        .and_then(|v| v.strip_suffix(')'))
                        .context("malformed thumbnail camera vector")?
                        .split(',');
                    let mut xyz = [0f32; 3];
                    for v in &mut xyz {
                        *v = fields
                            .next()
                            .context("short thumbnail camera vector")?
                            .trim()
                            .parse()?;
                        ensure!(v.is_finite(), "nonfinite thumbnail camera vector");
                    }
                    ensure!(
                        fields.next().is_none() && xyz != [0.; 3],
                        "invalid thumbnail camera direction"
                    );
                    direction = Some(xyz);
                }
                _ => {}
            }
        }
        let direction = direction.context("missing lot camera direction")?;
        let fov = fov.context("missing lot camera field of view")?;
        ensure!(
            fitted && scale.is_finite() && scale > 0. && fov > 0. && fov < std::f32::consts::PI,
            "invalid lot camera projection"
        );
        Ok(Self {
            direction,
            fov,
            scale,
        })
    }
}

impl Camera {
    fn view(&self, lot: &OpenLot, frame: LotThumbnailV1) -> Result<(CameraView, LotFrameOptions)> {
        let view = building_view(frame.group, |level| lot.level_id(level))?;
        let camera = lot.thumbnail_camera(
            frame.extent,
            frame.view,
            self.direction,
            self.fov,
            self.scale,
        )?;
        let options = LotFrameOptions {
            view,
            roofs: RoofVisibility::ExteriorOnly,
            light: SceneLight::default(),
        };
        Ok((camera, options))
    }
}

/// Brings an open lot to the current state of the world, without the
/// Sims and what they hold.
fn refresh(
    lot: &mut OpenLot,
    id: u64,
    sources: LiveSceneSources,
    (device, queue, preview): (&wgpu::Device, &wgpu::Queue, &PreviewRenderer),
) -> Result<()> {
    sources.refresh_structure(lot, id, (device, queue, preview))?;
    let created = created_models::read(sources.created_models, id)?;
    let mut positions = Vec::new();
    clocks::positions(sources.positions, id, &mut positions)?;
    lot.set_clock_poses(&positions);
    lot.set_created_models(device, &created)?;
    let (materials, overlays, _, geometry, states) = sources
        .materials
        .snapshot(lot.material_owners(), &created)?;
    lot.set_design_images(&materials, |key| sources.materials.design_image(key))?;
    lot.set_object_materials(&materials);
    lot.set_object_overlays(&overlays);
    lot.set_geometry_states(&geometry);
    lot.set_material_states(&states);
    lot.set_suppressed_models(&sources.materials.suppressed(lot.material_owners())?);
    lot.set_lights(&created_models::read_lights(sources.lot_lights, id)?);
    lot.refresh_floor_marks(floor_marks::read(sources.floor_marks, id)?)
}

impl SavedSceneRenderer {
    /// The picture of a lot that the viewport holds in its present state.
    fn picture_of_open_lot(
        &mut self,
        sources: Option<LiveSceneSources>,
        frame: LotThumbnailV1,
    ) -> Result<Option<Vec<u8>>> {
        let state = LotState::read(sources, frame.lot)?;
        let Some((opened, lot, _)) = self.lots.get_mut(&frame.lot) else {
            return Ok(None);
        };
        if *opened != state {
            return Ok(None);
        }
        // The next live frame sets everything that `refresh` changes. Until
        // then the window keeps its image.
        self.last_view = None;
        let gpu = (&self.device, &self.queue);
        if let Some(sources) = sources {
            refresh(lot, frame.lot, sources, (gpu.0, gpu.1, &self.preview))?;
        }
        let (camera, options) = Camera::installed(lot)?.view(lot, frame)?;
        let target = RenderTarget::new(&self.device, frame.extent);
        lot.draw_snapshot(
            gpu,
            &self.preview,
            &self.renderer,
            &target,
            &camera,
            &options,
        )?;
        sims::portrait::readback(gpu, &target).map(Some)
    }
}

fn building_view(group: u32, level_id: impl FnOnce(i32) -> Option<u32>) -> Result<BuildingView> {
    let Some(index) = group.checked_sub(1) else {
        return Ok(BuildingView::Exterior);
    };
    let id = level_id((index / 2) as i32).context("lot thumbnail floor is absent")?;
    Ok(if index & 1 == 0 {
        BuildingView::WallsDown(id)
    } else {
        BuildingView::WallsUp(id)
    })
}

struct Resident {
    id: u64,
    lot: OpenLot,
    camera: Camera,
}

impl Resident {
    fn load(
        renderer: &SavedSceneRenderer,
        game: &Path,
        selection: &SavedLotSelection,
        sources: Option<LiveSceneSources>,
    ) -> Result<Self> {
        let path = selection
            .world
            .to_str()
            .context("saved world path is not Unicode")?;
        let preset = format!("world:{path}#{}", selection.key);
        let user = std::env::var_os("OPENHOOD_USER_DIR")
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from);
        let id = selection.key.instance;
        let edits = match sources {
            Some(sources) => lot_edits::read(sources.lot_edits, id)?,
            None => Vec::new(),
        };
        let mut lot = surface_setup::rest(|| {
            open_lot_until(
                &preset,
                (&[], edits),
                (Some(game), user.as_deref()),
                0,
                ASSET_BUDGET,
                (&renderer.device, &renderer.queue),
                &renderer.preview,
                (&AtomicBool::new(false), &|| Box::new(surface_setup::work())),
            )
        })?;
        let camera = Camera::installed(&lot)?;
        if let Some(sources) = sources {
            let gpu = (&renderer.device, &renderer.queue, &*renderer.preview);
            refresh(&mut lot, id, sources, gpu)?;
        }
        Ok(Self { id, lot, camera })
    }

    fn pixels(&mut self, renderer: &SavedSceneRenderer, frame: LotThumbnailV1) -> Result<Vec<u8>> {
        let (camera, options) = self.camera.view(&self.lot, frame)?;
        let target = RenderTarget::new(&renderer.device, frame.extent);
        let gpu = (&renderer.device, &renderer.queue);
        let start = Instant::now();
        loop {
            let (status, _) = self.lot.draw(
                gpu,
                &renderer.preview,
                &renderer.renderer,
                &target,
                &camera,
                &options,
            )?;
            if status.settled() && self.lot.interior_lightmaps_ready() {
                break;
            }
            ensure!(
                start.elapsed() < Duration::from_secs(60),
                "lot thumbnail asset deadline exceeded"
            );
            // A window that is set up gets its turn between two frames.
            surface_setup::rest(|| renderer.device.poll(wgpu::PollType::wait_indefinitely()))?;
        }
        sims::portrait::readback(gpu, &target)
    }
}

#[derive(Default)]
pub(super) struct Snapshot(Option<Resident>);

impl Snapshot {
    pub(super) fn render(
        &mut self,
        renderer: &mut SavedSceneRenderer,
        game: &Path,
        selection: &SavedLotSelection,
        sources: Option<LiveSceneSources>,
        frame: LotThumbnailV1,
    ) -> Result<Vec<u8>> {
        let validation = renderer
            .device
            .push_error_scope(wgpu::ErrorFilter::Validation);
        let result = (|| {
            if let Some(pixels) = renderer.picture_of_open_lot(sources, frame)? {
                self.0.take();
                return Ok(pixels);
            }
            if frame.first != 0
                || self
                    .0
                    .as_ref()
                    .map_or(true, |resident| resident.id != frame.lot)
            {
                self.0.take();
                self.0 = Some(Resident::load(renderer, game, selection, sources)?);
            }
            self.0
                .as_mut()
                .context("lot thumbnail unavailable")?
                .pixels(renderer, frame)
        })();
        if frame.last != 0 || result.is_err() {
            self.0.take();
        }
        finish_gpu_work(&renderer.device, validation)?;
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_exterior_and_both_wall_modes_follow_the_signed_lot_levels() -> Result<()> {
        assert_eq!(building_view(0, |_| panic!())?, BuildingView::Exterior);
        let id = |level: i32| (level <= 1).then_some(level as u32 + 2);
        assert_eq!(building_view(1, id)?, BuildingView::WallsDown(2));
        assert_eq!(building_view(2, id)?, BuildingView::WallsUp(2));
        assert_eq!(building_view(3, id)?, BuildingView::WallsDown(3));
        assert_eq!(building_view(4, id)?, BuildingView::WallsUp(3));
        assert!(building_view(u32::MAX, id).is_err());
        Ok(())
    }

    #[test]
    fn installed_projection_ignores_other_kinds_and_comments() -> Result<()> {
        let camera = Camera::parse(b"[unrelated]\nFOV=nan\n[DefaultLot]\nPositionFromScale=true\nView=(1, -2, 3)\nFOV=67 ; deg\nScaleModifier=1.4\n")?;
        assert_eq!(camera.direction, [1., -2., 3.]);
        assert_eq!(camera.fov, 67f32.to_radians());
        assert_eq!(camera.scale, 1.4);
        assert!(Camera::parse(b"[DefaultLot]\nView=(1,2,nan)\n").is_err());
        Ok(())
    }

    /// The picture from the lot of the window against that of a lot opened
    /// for it. Prints what both cost. The machine decides the numbers.
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR, OPENHOOD_BOOT_SAVE and a GPU"]
    fn the_open_home_lot_gives_the_picture_of_a_lot_opened_for_it() -> Result<()> {
        let _test = super::super::INSTALLED_SCENE_TEST
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let game = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
        let save = std::env::var_os("OPENHOOD_BOOT_SAVE").context("set OPENHOOD_BOOT_SAVE")?;
        let (game, home) = (Path::new(&game), SavedLotSelection::open(Path::new(&save))?);
        let mut renderer = SavedSceneRenderer::open()?;
        let mut alone = Vec::new();
        let frames =
            [([256; 2], 0), ([128; 2], 0), ([256; 2], 1), ([256; 2], 2)].map(|(extent, group)| {
                LotThumbnailV1 {
                    lot: home.key.instance,
                    extent,
                    group,
                    first: 1,
                    last: 1,
                    ..Default::default()
                }
            });
        for frame in frames {
            let start = Instant::now();
            alone.push(Snapshot::default().render(&mut renderer, game, &home, None, frame)?);
            eprintln!("a lot of its own: {:.1?}", start.elapsed());
        }
        renderer.open_now(game, &home, None)?;
        while !renderer.draw(game, &home, None)?.status.settled() {}
        for _ in 0..20 {
            renderer.draw(game, &home, None)?;
        }
        // A passing fade of the live view stays out of the picture.
        for (_, lot, _) in renderer.lots.values_mut() {
            let faded: Vec<_> = lot.material_owners().iter().map(|&id| (id, 0.4)).collect();
            assert!(!faded.is_empty());
            lot.set_faded_models(&faded);
        }
        for (frame, alone) in frames.into_iter().zip(alone) {
            let start = Instant::now();
            let open = Snapshot::default().render(&mut renderer, game, &home, None, frame)?;
            let time = start.elapsed();
            assert_eq!(open.len(), alone.len());
            let differ = open.iter().zip(&alone).map(|(a, b)| a.abs_diff(*b));
            let mean = differ.clone().map(f64::from).sum::<f64>() / open.len() as f64;
            let far = differ.filter(|d| *d > 16).count() as f64 / open.len() as f64;
            eprintln!("the open lot: {time:.1?}, mean difference {mean:.3}, {far:.4} far off");
            assert!(mean < 2. && far < 0.02);
        }
        Ok(())
    }

    /// Prints what a picture costs. The machine decides the numbers.
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR, OPENHOOD_BOOT_SAVE and a GPU"]
    fn the_home_and_the_community_lots_are_drawn_for_their_pictures() -> Result<()> {
        let _test = super::super::INSTALLED_SCENE_TEST
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let game = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
        let save = std::env::var_os("OPENHOOD_BOOT_SAVE").context("set OPENHOOD_BOOT_SAVE")?;
        let home = SavedLotSelection::open(Path::new(&save))?;
        let package = oh_dbpf::Package::open(&home.world)?;
        let mut lots = vec![home.key];
        for key in home.world_lots()? {
            let entry = package.entries().iter().find(|entry| entry.tgi == key);
            let bytes = package.read(entry.context("missing saved lot")?)?;
            if oh_formats::lot::parse_description(&bytes)?.class != 0 {
                lots.push(key);
            }
        }
        assert!(lots.len() > 1);
        let renderer = SavedSceneRenderer::open()?;
        for key in lots {
            let selection = SavedLotSelection {
                world: home.world.clone(),
                key,
            };
            let frame = LotThumbnailV1 {
                lot: key.instance,
                extent: [256, 256],
                first: 1,
                last: 1,
                ..Default::default()
            };
            let start = Instant::now();
            let mut lot = Resident::load(&renderer, Path::new(&game), &selection, None)
                .with_context(|| format!("open {key}"))?;
            let opened = start.elapsed();
            let pixels = lot.pixels(&renderer, frame);
            let pixels = pixels.with_context(|| format!("draw {key}"))?;
            let first = start.elapsed();
            lot.pixels(&renderer, frame)?;
            eprintln!(
                "{key} opened in {opened:.1?}, first picture {:.1?}, second {:.1?}",
                first - opened,
                start.elapsed() - first
            );
            assert_eq!(pixels.len(), 256 * 256 * 4);
            assert!(pixels.chunks_exact(4).any(|pixel| pixel != &pixels[..4]));
        }
        Ok(())
    }
}
