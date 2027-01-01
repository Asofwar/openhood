//! Exercise the actual instance pass, including image and mesh cache keys.
use super::*;
use crate::lot_data::objects::LotObjectGpu;
use crate::viewer_data::ColorLod;
use glam::Vec3;
use oh_render::preview::{
    wgpu, PreviewRenderer, RenderTarget, SceneBatches, SceneLight, SceneRenderer,
};

mod overlays;

struct View {
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: PreviewRenderer,
    gpu: LotObjectGpu,
}

impl View {
    fn new() -> Result<Self> {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        if cfg!(windows) {
            descriptor.backends = wgpu::Backends::DX12;
        }
        let instance = wgpu::Instance::new(descriptor);
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let renderer = PreviewRenderer::new(&device, &queue);
        let gpu = LotObjectGpu::new(&device, 2, 128 << 20)?;
        Ok(Self {
            device,
            queue,
            renderer,
            gpu,
        })
    }

    fn draw(&mut self, frame: &ObjectFrame, camera: &CameraView) -> Result<Vec<u8>> {
        const SIDE: u32 = 128;
        let validation = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let target = RenderTarget::new(&self.device, [SIDE; 2]);
        let stats = self.gpu.draw(
            (&self.device, &self.queue),
            &self.renderer,
            &target,
            camera,
            frame,
        )?;
        assert_eq!(stats.omitted_by_budget, 0);
        assert_eq!(stats.batches, frame.groups.len());
        assert!(stats.draw_calls > 0);
        self.read(&target, validation)
    }

    /// The picture of the scene passes, which mix glows with the solid parts.
    fn draw_scene(&mut self, frame: &ObjectFrame, camera: &CameraView) -> Result<Vec<u8>> {
        let gpu = (&self.device, &self.queue);
        let validation = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let scene = SceneRenderer::new(&self.device, &self.renderer, Default::default())?;
        let target = RenderTarget::new(&self.device, [128; 2]);
        let objects = self.gpu.prepare(gpu, &self.renderer, frame)?;
        let batches = SceneBatches {
            surfaces: &[],
            objects: Some(objects.scene_instances()),
        };
        let light = SceneLight {
            shadows: false,
            ..Default::default()
        };
        scene.draw(gpu, &self.renderer, &target, camera, &batches, light)?;
        self.read(&target, validation)
    }

    fn read(&self, target: &RenderTarget, validation: wgpu::ErrorScopeGuard) -> Result<Vec<u8>> {
        let [width, height] = target.size;
        ensure!(
            (4 * width).is_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT),
            "unaligned readback"
        );
        let pixels = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("saved material readback"),
            size: (4 * width * height).into(),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            target.color.texture().as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &pixels,
                layout: wgpu::TexelCopyBufferLayout {
                    bytes_per_row: Some(4 * width),
                    ..Default::default()
                },
            },
            target.color.texture().size(),
        );
        encoder.map_buffer_on_submit(&pixels, wgpu::MapMode::Read, .., |result| result.unwrap());
        self.queue.submit([encoder.finish()]);
        self.device.poll(wgpu::PollType::wait_indefinitely())?;
        if let Some(error) = pollster::block_on(validation.pop()) {
            return Err(error).context("material draw failed validation");
        }
        let bytes = pixels.slice(..).get_mapped_range()?.to_vec();
        Ok(bytes)
    }
}

/// A camera whose distance selects one LOD of the first placement. A longer lens keeps the
/// projected size of a view from `reach` mesh radii, so every LOD fills the target alike.
fn lod_view(
    objects: &mut LotObjects,
    levels: &[ColorLod],
    index: usize,
    direction: Vec3,
    reach: f32,
) -> Result<CameraView> {
    let placement = &objects.placements[0];
    let mesh = &levels[index].mesh;
    let center = Vec3::from_array(placement.transform.transform_point(mesh.center));
    let near = mesh.radius * reach;
    let offset = center.distance(placement.position);
    let ranges: Option<Vec<_>> = levels
        .iter()
        .map(|level| level.distances.filter(|[near, far]| far > near))
        .collect();
    // The current LOD holds its whole range, so go past the end of the previous one.
    let distance = match ranges.as_deref() {
        Some(ranges) if index > 0 => near.max((ranges[index - 1][1] + offset) * 1.01),
        Some(ranges) => near.min((ranges[0][1] - offset) * 0.99),
        None => near,
    };
    ensure!(distance > mesh.radius, "LOD {index} ends inside the mesh");
    let eye = center + direction.normalize() * distance;
    // Models without authored ranges switch at doublings of the lot's own distance.
    let lod_distance = eye.distance(placement.position) / 2f32.powf(index as f32 - 0.5);
    objects.lod_distance = lod_distance;
    let lens = 2. * ((std::f32::consts::FRAC_PI_4 / 2.).tan() * near / distance).atan();
    let depths = [
        (distance - 2. * mesh.radius).max(0.001),
        distance + 2. * mesh.radius,
    ];
    CameraView::look_at_with_horizontal_fov(eye.to_array(), center.to_array(), 1., depths, lens)
}

#[test]
#[ignore = "requires a GPU adapter without a window"]
fn a_geometry_state_changes_only_the_instance_that_selected_it() -> Result<()> {
    let mut pair = Pair::new()?;
    let mut view = View::new()?;
    let mut draw = |rows: &[(u64, u32)]| {
        pair.objects.set_geometry_states(rows);
        let frame = pair.frame(0, &[])?;
        view.draw(&frame, &pair.near)
    };
    let before = draw(&[])?;
    // The model does not have this state and keeps its own triangles.
    assert!(before == draw(&[(FIRST, STATE + 1)])?);
    let changed = draw(&[(FIRST, STATE)])?;
    assert!(before == draw(&[])?);
    let mut sides = [0; 2];
    let (initial, _) = before.as_chunks::<4>();
    let (updated, _) = changed.as_chunks::<4>();
    for (index, (a, b)) in initial.iter().zip(updated).enumerate() {
        sides[(index % 128) / 64] += u32::from(a != b);
    }
    assert_ne!(sides[0] == 0, sides[1] == 0, "changed pixels: {sides:?}");
    Ok(())
}

#[test]
#[ignore = "requires a GPU adapter without a window"]
fn a_material_state_lights_the_glow_of_the_instance_that_selected_it() -> Result<()> {
    use oh_formats::rcol::Blend;
    let glow = |light| Blend::Glow {
        diffuse: [light, light, light, 1.],
        contour: 0.,
        fade: 1000.,
    };
    let mut pair = Pair::with(move |lod| {
        lod.blends = vec![(0, glow(0.))];
        lod.blend_states = vec![(STATE, 0, Some(glow(0.5)))];
    })?;
    let mut view = View::new()?;
    let mut draw = |rows: &[(u64, u32)]| {
        pair.objects.set_material_states(rows);
        let frame = pair.frame(0, &[])?;
        view.draw_scene(&frame, &pair.near)
    };
    let off = draw(&[])?;
    // The model does not have this state, so its lamp stays off.
    assert!(off == draw(&[(FIRST, STATE + 1)])?);
    let on = draw(&[(FIRST, STATE)])?;
    assert!(off == draw(&[])?);
    let mut sides = [0; 2];
    let (dark, _) = off.as_chunks::<4>();
    let (lit, _) = on.as_chunks::<4>();
    for (index, (a, b)) in dark.iter().zip(lit).enumerate() {
        assert!(a.iter().zip(b).all(|(a, b)| a <= b), "a glow only adds");
        sides[(index % 128) / 64] += u32::from(a != b);
    }
    assert_ne!(sides[0] == 0, sides[1] == 0, "changed pixels: {sides:?}");
    Ok(())
}

#[test]
#[ignore = "requires a GPU adapter without a window"]
fn a_material_state_lights_the_windows_of_the_instance_that_selected_it() -> Result<()> {
    let mut view = View::new()?;
    let mut draw = |pair: &mut Pair, rows: &[(u64, u32)]| {
        pair.objects.set_material_states(rows);
        let frame = pair.frame(0, &[])?;
        view.draw_scene(&frame, &pair.near)
    };
    let plain = draw(&mut Pair::new()?, &[])?;
    // Without light the pipeline of the maps gives the same picture as the regular one.
    assert!(plain == draw(&mut windows(Some(0.), 1.)?, &[])?);
    let mut pair = windows(None, 1.)?;
    assert!(plain == draw(&mut pair, &[])?);
    let lit = draw(&mut pair, &[(FIRST, STATE)])?;
    let mut sides = [0; 2];
    let pixels = plain.as_chunks::<4>().0.iter().zip(lit.as_chunks::<4>().0);
    for (index, (a, b)) in pixels.enumerate() {
        assert!(a.iter().zip(b).all(|(a, b)| a <= b), "{a:?} {b:?}");
        sides[(index % 128) / 64] += u32::from(a != b);
    }
    assert_ne!(sides[0] == 0, sides[1] == 0, "changed pixels: {sides:?}");
    Ok(())
}

#[test]
#[ignore = "requires a GPU adapter without a window"]
fn a_material_state_colours_the_instance_that_selected_it() -> Result<()> {
    use oh_formats::rcol::DiffuseUse;
    let wilted = |lod: &mut crate::viewer_data::ColorLod| {
        let diffuse = DiffuseUse {
            color: [0.5; 3],
            cutoff: 0.,
            shine: None,
        };
        lod.diffuse_uses.states = vec![(STATE, 0, Some(diffuse))];
    };
    let mut view = View::new()?;
    let mut draw = |pair: &mut Pair, rows: &[(u64, u32)]| {
        pair.objects.set_material_states(rows);
        let frame = pair.frame(0, &[])?;
        view.draw_scene(&frame, &pair.near)
    };
    let mut pair = Pair::with(wilted)?;
    let fresh = draw(&mut pair, &[])?;
    let dark = draw(&mut pair, &[(FIRST, STATE)])?;
    assert!(fresh == draw(&mut pair, &[])?);
    let mut sides = [0; 2];
    let pixels = fresh.as_chunks::<4>().0.iter().zip(dark.as_chunks::<4>().0);
    for (index, (a, b)) in pixels.enumerate() {
        assert!(a.iter().zip(b).all(|(a, b)| a >= b), "{a:?} {b:?}");
        sides[(index % 128) / 64] += u32::from(a != b);
    }
    assert_ne!(sides[0] == 0, sides[1] == 0, "changed pixels: {sides:?}");
    // The pipeline of lit windows has the same colour.
    let mut house = Pair::with(move |lod| {
        light_first_part(lod, Some(0.), 0.);
        wilted(lod);
    })?;
    assert!(dark == draw(&mut house, &[(FIRST, STATE)])?);
    Ok(())
}

/// A reflection is loaded in a room and outdoors, but only while the card has room.
#[test]
#[ignore = "requires a GPU adapter without a window"]
fn a_reflection_is_loaded_in_rooms_too_while_the_card_has_memory() -> Result<()> {
    use oh_formats::rcol::{DiffuseUse, Shine};
    let pair = || {
        Pair::with(|lod| {
            let shine = Shine {
                map: texture(lod.key, 4),
                color: [1.; 3],
                power: 20.,
                offset: 0.1,
                level: 0.,
            };
            let diffuse = DiffuseUse {
                color: [1.; 3],
                cutoff: 0.,
                shine: Some(shine),
            };
            lod.diffuse_uses.states = vec![(STATE, 0, Some(diffuse))];
        })
    };
    let mut view = View::new()?;
    let settle = |pair: &mut Pair, gpu: &LotObjectGpu| -> Result<ObjectFrame> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let eye = (&pair.near, None, None);
            let now = Instant::now();
            let frame = (pair.objects)
                .update_views(&pair.assets, eye, None, now, Some(gpu))
                .main;
            let ready = (frame.objects.values()).all(|state| *state == ObjectStatus::Ready);
            if ready && !frame.groups.is_empty() {
                return Ok(frame);
            }
            ensure!(Instant::now() < deadline, "{:?}", frame.objects);
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    let shining = |frame: &ObjectFrame| -> Vec<usize> {
        let groups = frame.groups.iter().filter(|group| !group.shines.is_empty());
        let instances = groups.flat_map(|group| &group.instances);
        instances.map(|instance| instance.placement_index).collect()
    };
    let mut rooms = pair()?;
    (rooms.objects).set_material_states(&[(FIRST, STATE), (SECOND, STATE)]);
    rooms.objects.placements[0].in_room = true;
    let mut shown = shining(&settle(&mut rooms, &view.gpu)?);
    shown.sort_unstable();
    assert_eq!(shown, [0, 1]);

    let mut street = pair()?;
    street.objects.set_material_states(&[(FIRST, STATE)]);
    let frame = settle(&mut street, &view.gpu)?;
    assert_eq!(shining(&frame), [0]);
    let gpu = (&view.device, &view.queue);
    let draw = |gpu_cache: &mut LotObjectGpu, frame: &ObjectFrame| -> Result<(usize, u64)> {
        // No cursor is over the picture, and the main view still counts.
        let (drawn, _) =
            gpu_cache.prepare_with_terrain_shadow(gpu, &view.renderer, frame, None, None)?;
        Ok((drawn.stats.omitted_by_budget, drawn.stats.resident_bytes))
    };
    let (_, full) = draw(&mut view.gpu, &frame)?;
    assert!(view.gpu.takes_shine());
    // One byte less, and the object stays without its map, which is not loaded again.
    let mut tight = LotObjectGpu::new(&view.device, 2, full - 1)?;
    assert_eq!(draw(&mut tight, &frame)?.0, 0);
    assert!(!tight.takes_shine());
    assert!(shining(&settle(&mut street, &tight)?).is_empty());
    // With room again the map is loaded, and the object stays in sight meanwhile.
    let mut later = pair()?;
    later.objects.set_material_states(&[(FIRST, STATE)]);
    let plain = settle(&mut later, &tight)?;
    assert!(shining(&plain).is_empty());
    tight.set_budget(full + (1 << 20));
    draw(&mut tight, &plain)?;
    assert!(tight.takes_shine());
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let eye = (&later.near, None, None);
        let frame = (later.objects)
            .update_views(&later.assets, eye, None, Instant::now(), Some(&tight))
            .main;
        let shown = (frame.objects.values()).all(|state| *state == ObjectStatus::Ready);
        assert!(shown, "the object disappeared");
        if shining(&frame) == [0] {
            break;
        }
        ensure!(Instant::now() < deadline, "the map never came");
        std::thread::sleep(Duration::from_millis(1));
    }
    Ok(())
}

#[test]
#[ignore = "requires a GPU adapter without a window"]
fn a_lit_window_that_looks_up_glows() -> Result<()> {
    let mut pair = Pair::with(|lod| {
        light_first_part(lod, None, 1.);
        for vertex in &mut lod.mesh.vertices {
            vertex.normal = [0., 1., 0.];
        }
    })?;
    let mut view = View::new()?;
    let mut draw = |rows: &[(u64, u32)]| {
        pair.objects.set_material_states(rows);
        let frame = pair.frame(0, &[])?;
        view.draw_scene(&frame, &pair.near)
    };
    assert!(draw(&[])? != draw(&[(FIRST, STATE)])?);
    Ok(())
}

#[test]
#[ignore = "requires the installed game and a GPU"]
fn the_windows_of_an_installed_building_light_up_in_the_evening() -> Result<()> {
    lights_up(0x5800_0001, 0x587a_ae02)
}

/// The lit rooms of the city hall lie behind panes of glass. Without them
/// about 50 pixels change.
#[test]
#[ignore = "requires the installed game and a GPU"]
fn the_rooms_of_the_installed_city_hall_show_through_its_windows() -> Result<()> {
    lights_up(1, 0x005f_a318)
}

fn lights_up(group: u32, instance: u64) -> Result<()> {
    use crate::lot_data::objects::open_assets;
    use crate::viewer_data::{load_geometry, TextureOptions};
    use oh_assets::catalog::Catalog;
    // FNV32 of `OpenManyLights1`, which RabbitHole selects after sunset.
    const LIGHTS: u32 = 0x5137_1ab8;
    let root = std::env::var_os("OPENHOOD_GAME_DIR").context("missing OPENHOOD_GAME_DIR")?;
    let install = oh_vfs::GameInstall::discover(&std::path::PathBuf::from(root))?;
    let vfs = Vfs::new(install.sources().to_vec())?;
    let model = Tgi {
        type_id: types::MODL,
        group,
        instance,
    };
    let (_, _, levels) = load_geometry(&vfs, &Catalog::new(&vfs, 0)?, model)?;
    let options = TextureOptions {
        bc: false,
        max_dimension: 4096,
    };
    let assets = open_assets(vfs, 2, 512 << 20, 0, options)?;
    let mut lot = demo::courtyard();
    lot.objects.truncate(1);
    let object = &mut lot.objects[0];
    object.model.0 = model;
    (object.position, object.yaw, object.scale) = ([4., 0., 4.], 0., 1.);
    let ids = BTreeMap::from([(object.id, FIRST)]);
    let mut objects = LotObjects::new(&lot, 10.)?;
    objects.bind_native_ids(&ids, &Default::default());
    let mut view = View::new()?;
    view.gpu = LotObjectGpu::new(&view.device, 2, 512 << 20)?;
    let mut changed = 0;
    for side in [Vec3::X, Vec3::NEG_X, Vec3::Z, Vec3::NEG_Z] {
        let direction = side + Vec3::Y * 0.3;
        let camera = lod_view(&mut objects, &levels, 0, direction, 2.5)?;
        let camera = camera.with_light_profile(0.2, 0., [-1.; 2]);
        let mut draw = |rows: &[(u64, u32)]| {
            objects.set_material_states(rows);
            let deadline = Instant::now() + Duration::from_secs(60);
            loop {
                let frame = objects.update(&assets, &camera);
                let mut states = frame.objects.values();
                if !frame.groups.is_empty() && states.all(|state| *state == ObjectStatus::Ready) {
                    return view.draw_scene(&frame, &camera);
                }
                ensure!(Instant::now() < deadline, "{:?}", frame.objects);
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let (dark, lit) = (draw(&[])?, draw(&[(FIRST, LIGHTS)])?);
        let pixels = dark.as_chunks::<4>().0.iter().zip(lit.as_chunks::<4>().0);
        changed += pixels
            .filter(|(a, b)| {
                a[..3]
                    .iter()
                    .zip(&b[..3])
                    .any(|(a, b)| *b > a.saturating_add(20))
            })
            .count();
    }
    assert!(changed > 100, "brighter pixels: {changed}");
    Ok(())
}

#[test]
#[ignore = "requires a GPU adapter without a window"]
fn a_material_state_turns_off_the_bright_part_of_the_instance_that_selected_it() -> Result<()> {
    let mut pair = car()?;
    let mut view = View::new()?;
    let mut draw = |rows: &[(u64, u32)]| {
        pair.objects.set_material_states(rows);
        let frame = pair.frame(0, &[])?;
        view.draw_scene(&frame, &pair.near)
    };
    let on = draw(&[])?;
    let off = draw(&[(FIRST, STATE)])?;
    assert!(on == draw(&[])?);
    let mut sides = [0; 2];
    let pixels = on.as_chunks::<4>().0.iter().zip(off.as_chunks::<4>().0);
    for (index, (a, b)) in pixels.enumerate() {
        sides[(index % 128) / 64] += u32::from(a != b);
    }
    assert_ne!(sides[0] == 0, sides[1] == 0, "changed pixels: {sides:?}");
    Ok(())
}

#[test]
#[ignore = "requires a GPU adapter without a window"]
fn diffuse_and_reset_affect_only_the_selected_instance_pixels() -> Result<()> {
    let mut pair = Pair::new()?;
    let mut view = View::new()?;
    let before = view.draw(&pair.frame(0, &[])?, &pair.near)?;
    let changed = view.draw(&pair.frame(0, &pair.changes())?, &pair.near)?;
    let reset = view.draw(&pair.frame(0, &[])?, &pair.near)?;
    assert!(before == reset);
    let mut sides = [0; 2];
    let (initial, _) = before.as_chunks::<4>();
    let (updated, _) = changed.as_chunks::<4>();
    for (index, (a, b)) in initial.iter().zip(updated).enumerate() {
        if a != b {
            sides[(index % 128) / 64] += 1;
        }
    }
    eprintln!("changed pixels per half: {sides:?}");
    assert_ne!(sides[0] == 0, sides[1] == 0);
    Ok(())
}

#[test]
#[ignore = "requires installed game packages and a GPU adapter without a window"]
fn installed_named_materials_render_and_reset_across_lods() -> Result<()> {
    use oh_vfs::GameInstall;
    use std::path::PathBuf;

    let root = std::env::var_os("OPENHOOD_GAME_DIR").context("missing installation")?;
    let install = GameInstall::discover(&PathBuf::from(root))?;
    // The third model uses the same diffuse map per group across both named states.
    for (key, minimum_lods, changes_diffuse) in [
        ("01661233:00000001:00000000008E0FC4", 1, true),
        ("01661233:00000001:000000000005ABFC", 2, true),
        ("01661233:00000001:0000000000187FBF", 3, false),
    ] {
        let changes = draw_installed_model(&install, key.parse()?, minimum_lods)?;
        assert!(
            changes.iter().all(|&n| (n > 0) == changes_diffuse),
            "{key}: {changes:?}"
        );
    }
    Ok(())
}

/// The black saloon of the townspeople under the clear noon sky of the installation.
/// `OPENHOOD_TEST_SHINE_OUTPUT` names a folder for the two pictures.
#[test]
#[ignore = "requires the installed game and a GPU"]
fn the_paint_of_the_installed_car_shines_with_advanced_rendering() -> Result<()> {
    use crate::lot_data::{installed::daylight, objects::open_assets};
    use crate::viewer_data::{self, load_geometry, TextureOptions};
    use oh_assets::catalog::Catalog;
    use oh_render::preview::{GammaCurve, MirrorMode, SceneProbe, SkyGradient};
    use std::path::PathBuf;
    const SIDE: u32 = 512;

    let root = std::env::var_os("OPENHOOD_GAME_DIR").context("missing OPENHOOD_GAME_DIR")?;
    let root = PathBuf::from(root);
    let install = oh_vfs::GameInstall::discover(&root)?;
    let vfs = Vfs::new(install.sources().to_vec())?;
    let model: Tgi = "01661233:00000001:0000000000F7EECA".parse()?;
    let (_, _, levels) = load_geometry(&vfs, &Catalog::new(&vfs, 0)?, model)?;
    let sky = daylight::clear_noon_sky(&root, 0.)?;
    let gradient = SkyGradient::new(sky.colors, sky.toward_sun)?.with_world_dome([0.; 3], 0.)?;
    let dome = daylight::clear_noon_probe_dome(&root)?.context("no dome")?;
    let (fallback, _) = viewer_data::load_default_diffuse_probe(&vfs, 64, 256 * 1024)?;
    let (reference, _) = viewer_data::load_sky_reflection_placeholder(&vfs, 256, 2 << 20)?;
    let options = TextureOptions {
        bc: false,
        max_dimension: 4096,
    };
    let assets = open_assets(vfs, 2, 512 << 20, 0, options)?;
    let mut lot = demo::courtyard();
    lot.objects.truncate(1);
    let object = &mut lot.objects[0];
    object.model.0 = model;
    (object.position, object.yaw, object.scale) = ([4., 0., 4.], 0., 1.);
    let mut objects = LotObjects::new(&lot, 10.)?;
    let camera = lod_view(&mut objects, &levels, 0, Vec3::new(1., 0.5, 0.8), 2.5)?
        .with_sun_color([1.; 3])
        .with_gamma_curve(GammaCurve::new([2.2; 3])?);

    let mut view = View::new()?;
    let gpu = (&view.device, &view.queue);
    let scene = SceneRenderer::new(&view.device, &view.renderer, Default::default())?;
    let light = SceneLight {
        toward_light: sky.toward_sun,
        shadows: false,
        ..Default::default()
    };
    let mut probe = SceneProbe::new(&view.device, &view.renderer, 64)?;
    probe.configure_exterior_diffuse(dome, fallback)?;
    probe.configure_capture_sky(gradient, reference);
    probe.prepare_diffuse_fallback(gpu)?;
    probe.set_raw_capture_color(true);
    let empty = SceneBatches {
        surfaces: &[],
        objects: None,
    };
    scene.capture_probe(
        gpu,
        &view.renderer,
        &mut probe,
        (&camera, 0.),
        &empty,
        light,
    )?;
    view.device.poll(wgpu::PollType::wait_indefinitely())?;
    ensure!(probe.poll(gpu, &view.renderer, || 1.)?, "no capture");

    let mut pictures = Vec::new();
    for mode in [MirrorMode::Exterior, MirrorMode::Sharp] {
        view.gpu = LotObjectGpu::new(&view.device, 2, 512 << 20)?.with_mirror_mode(mode);
        let deadline = Instant::now() + Duration::from_secs(60);
        let frame = loop {
            let eye = (&camera, None, None);
            let now = Instant::now();
            let frame = objects
                .update_views(&assets, eye, None, now, Some(&view.gpu))
                .main;
            let ready = frame
                .objects
                .values()
                .all(|state| *state == ObjectStatus::Ready);
            if !frame.groups.is_empty() && ready {
                break frame;
            }
            ensure!(Instant::now() < deadline, "{:?}", frame.objects);
            std::thread::sleep(Duration::from_millis(5));
        };
        let missing = &frame.missing_textures;
        ensure!(missing.is_empty(), "missing textures: {missing:?}");
        let gpu = (&view.device, &view.queue);
        let validation = view.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let target = RenderTarget::new(&view.device, [SIDE; 2]);
        let objects = view.gpu.prepare(gpu, &view.renderer, &frame)?;
        let batches = SceneBatches {
            surfaces: &[],
            objects: Some(objects.scene_instances()),
        };
        let eye = (&camera, 0., Some(&probe));
        scene.draw_with_probe(gpu, &view.renderer, &target, eye, &batches, light)?;
        pictures.push(view.read(&target, validation)?);
    }
    if let Some(folder) = std::env::var_os("OPENHOOD_TEST_SHINE_OUTPUT").map(PathBuf::from) {
        for (name, pixels) in ["off", "on"].iter().zip(&pictures) {
            let path = folder.join(format!("car-{name}.png"));
            image::save_buffer(path, pixels, SIDE, SIDE, image::ColorType::Rgba8)?;
        }
    }
    let pixels = |index: usize| pictures[index].as_chunks::<4>().0.iter();
    let pairs = || pixels(0).zip(pixels(1));
    let brighter = pairs()
        .filter(|(off, on)| on[2] > off[2].saturating_add(20))
        .count();
    let darker = pairs()
        .filter(|(off, on)| on[2].saturating_add(2) < off[2])
        .count();
    eprintln!("brighter {brighter} darker {darker}");
    assert!(brighter > 5_000 && darker == 0, "{brighter} and {darker}");
    Ok(())
}

fn draw_installed_model(
    install: &oh_vfs::GameInstall,
    model: Tgi,
    minimum_lods: usize,
) -> Result<Vec<usize>> {
    use crate::lot_data::objects::open_assets;
    use crate::viewer_data::{load_geometry, TextureOptions};
    use oh_assets::catalog::Catalog;
    use oh_formats::rcol;
    use std::collections::BTreeSet;

    let vfs = Vfs::new(install.sources().to_vec())?;
    let catalog = Catalog::new(&vfs, 0)?;
    let (_, _, levels) = load_geometry(&vfs, &catalog, model)?;
    ensure!(
        levels.len() >= minimum_lods,
        "missing model LODs for {model}"
    );
    let mut materials = BTreeMap::<u32, Vec<ObjectMaterial>>::new();
    {
        let mut seen = BTreeSet::new();
        let data = vfs.read(&vfs.get(&model).context("missing model")?)?;
        let graph = rcol::parse(&data)?;
        for lod in graph.lods()? {
            if !levels.iter().any(|level| level.key == lod.target) {
                continue;
            }
            let external;
            let source = if lod.is_external() {
                external = vfs.read(&vfs.get(&lod.target).context("missing MLOD")?)?;
                rcol::parse(&external)?
            } else {
                rcol::parse(&data)?
            };
            for variant in source.material_variants_for(lod.target)? {
                if variant.name == 0 || !seen.insert((variant.name, variant.lod, variant.group)) {
                    continue;
                }
                let Some(map) = variant
                    .textures
                    .iter()
                    .find(|b| b.parameter == rcol::DIFFUSE_MAP)
                else {
                    continue;
                };
                materials
                    .entry(variant.name)
                    .or_default()
                    .push(ObjectMaterial {
                        guid: FIRST,
                        lod: variant.lod,
                        group: variant.group,
                        diffuse: map.texture,
                    });
            }
        }
    }
    ensure!(
        !materials.is_empty(),
        "model has no selectable diffuse maps"
    );
    let assets = open_assets(
        vfs,
        2,
        128 << 20,
        0,
        TextureOptions {
            bc: false,
            max_dimension: 4096,
        },
    )?;
    let mut lot = demo::courtyard();
    lot.objects.truncate(1);
    let object = &mut lot.objects[0];
    object.model.0 = model;
    object.position = [4., 0., 4.];
    object.yaw = 0.;
    object.scale = 1.;
    let ids = BTreeMap::from([(object.id, FIRST)]);
    let mut objects = LotObjects::new(&lot, 10.)?;
    objects.bind_native_ids(&ids, &Default::default());
    let mut gpu = View::new()?;
    let mut changes = Vec::new();
    for (index, lod) in levels.iter().enumerate() {
        let mut changed = 0;
        let camera = lod_view(&mut objects, &levels, index, Vec3::new(0.5, 1., 0.6), 3.)?;
        let mut ready = |rows: &[ObjectMaterial]| -> Result<_> {
            objects.set_object_materials(rows);
            let deadline = Instant::now() + Duration::from_secs(20);
            loop {
                let frame = objects.update(&assets, &camera);
                if frame.groups.len() == 1 && frame.groups[0].lod_index == index {
                    ensure!(
                        frame.missing_textures.is_empty(),
                        "missing textures: {:?}",
                        frame.missing_textures
                    );
                    return Ok(frame);
                }
                ensure!(
                    Instant::now() < deadline,
                    "model did not settle: {:?}",
                    frame.objects
                );
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let before = gpu.draw(&ready(&[])?, &camera)?;
        for rows in materials.values() {
            let frame = ready(rows)?;
            for binding in rows.iter().filter(|r| r.lod == lod.key) {
                if let Some(part) = lod
                    .source_groups
                    .iter()
                    .position(|&g| g == Some(binding.group))
                {
                    assert_eq!(
                        frame.groups[0].colors[part].map(|t| t.key),
                        Some(binding.diffuse)
                    );
                }
            }
            let after = gpu.draw(&frame, &camera)?;
            changed += usize::from(before != after);
        }
        let reset = gpu.draw(&ready(&[])?, &camera)?;
        assert!(before == reset);
        changes.push(changed);
    }
    eprintln!(
        "model={model}, packages={}, lods={}, states={}, changed={changes:?}",
        install.sources().len(),
        levels.len(),
        materials.len()
    );
    Ok(changes)
}
