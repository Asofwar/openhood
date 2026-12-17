//! Exercise the actual instance pass, including image and mesh cache keys.
use super::*;
use crate::lot_data::objects::LotObjectGpu;
use oh_render::preview::{wgpu, PreviewRenderer, RenderTarget};

mod overlays;

struct View {
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: PreviewRenderer,
    gpu: LotObjectGpu,
}

impl View {
    fn new() -> Result<Self> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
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

fn draw_installed_model(
    install: &oh_vfs::GameInstall,
    model: Tgi,
    minimum_lods: usize,
) -> Result<Vec<usize>> {
    use crate::lot_data::objects::open_assets;
    use crate::viewer_data::{load_geometry, TextureOptions};
    use glam::Vec3;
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
        let center = Vec3::from_array(
            objects.placements[0]
                .transform
                .transform_point(lod.mesh.center),
        );
        let eye = center + Vec3::new(0.5, 1., 0.6).normalize() * (lod.mesh.radius * 3.);
        // Keep the same projected size while exercising each LOD's own material set.
        objects.lod_distance =
            eye.distance(objects.placements[0].position) / 2f32.powf(index as f32 - 0.5);
        let camera = CameraView::look_at(eye.to_array(), center.to_array(), 1., [0.001, 50.])?;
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
