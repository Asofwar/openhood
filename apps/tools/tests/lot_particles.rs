mod support;

use anyhow::{Context, Result};
use oh_render::{
    preview::{
        wgpu, CameraView, CascadeSettings, ParticlePass, ParticleSprite, PixelLayout,
        PreparedTexture, PreviewRenderer, RenderTarget, SceneBatches, SceneLight, SceneRenderer,
        StaticBatch,
    },
    terrain::TerrainGrid,
};
use oh_vfs::{GameInstall, Vfs};
use std::{collections::BTreeMap, path::PathBuf};

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR with the installed Swarm texture and a GPU"]
fn original_junk_glint_adds_color_and_respects_lot_depth() -> Result<()> {
    let root =
        PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").context("missing game installation")?);
    let vfs = Vfs::new(GameInstall::discover(&root)?.sources().to_vec())?;
    let mut source = oh_assets::swarm::load_particle_effect(&vfs, "ep2JunkPileTwinkleSmall")?
        .context("missing junk pile Swarm effect")?;
    assert_eq!(source.effect.components.len(), 5);
    let emitter = &source.effect.emitters[source.effect.components[0].emitter];
    let original = source
        .textures
        .remove(&emitter.draw.primary)
        .context("missing emitter image")?;
    let tgi = original.key;
    assert_eq!(tgi, "00B2D882:00000000:794456948D5D8EF7".parse()?);
    assert_eq!(original.dimensions, [64; 2]);
    let texture = PreparedTexture {
        size: original.dimensions,
        row_pitch: original.dimensions[0] * 4,
        layout: PixelLayout::Rgba8,
        data: original.rgba8,
    };
    let [r, g, b] = emitter.color[0];
    assert_eq!(
        (emitter.draw.mode_word, emitter.draw.mode_byte),
        (Some(0), Some(0))
    );
    assert_eq!((emitter.draw.sort_offset, emitter.align_mode), (0., 0));
    let key = (tgi.type_id, tgi.group, tgi.instance);
    let images = BTreeMap::from([(key, texture)]);
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let preview = PreviewRenderer::new(&device, &queue);
    let renderer = SceneRenderer::new(
        &device,
        &preview,
        CascadeSettings {
            resolution: 64,
            ..Default::default()
        },
    )?;
    let target = RenderTarget::new(&device, [65; 2]);
    let camera = CameraView::look_at([2., 5., 2.], [2., 0., 2.], 1., [0.1, 100.])?;
    let floor = TerrainGrid::new([1; 2], 4., &[0.; 4])?.mesh(1)?;
    let materials = preview.upload_images(&device, &queue, &[]);
    let mesh = preview.upload(&device, &floor, &materials, &[None])?;
    let surfaces = [StaticBatch {
        mesh: &mesh,
        parts: None,
    }];
    let scene = SceneBatches {
        surfaces: &surfaces,
        objects: None,
    };
    let mut particles = ParticlePass::new(&device);
    let mut render = |heights: &[f32]| -> Result<Vec<[u8; 4]>> {
        let sprites: Vec<_> = heights
            .iter()
            .map(|&height| ParticleSprite {
                key,
                position: [2., height, 2.],
                size: [0.5; 2],
                rotation: 0.,
                color: [r, g, b, 0.5],
                uv: [0., 0., 1., 1.],
            })
            .collect();
        particles.prepare(&device, &queue, &camera, &sprites, &images)?;
        renderer.draw_with_particles(
            (&device, &queue),
            &preview,
            &target,
            (&camera, 0., None, None),
            &scene,
            (
                SceneLight {
                    shadows: false,
                    ..Default::default()
                },
                Some(&particles),
            ),
        )?;
        support::read_texture(&device, &queue, target.color.texture())
    };
    let base = render(&[])?;
    assert_eq!(render(&[-0.5])?, base);
    let once = render(&[0.5])?;
    let twice = render(&[0.5, 0.5])?;
    let near = render(&[1.])?;
    let near_then_far = render(&[1., 0.5])?;
    let changed = once
        .iter()
        .zip(&base)
        .filter(|(a, b)| a[..3] != b[..3])
        .count();
    assert!(
        changed > 8,
        "visible particle changed only {changed} pixels"
    );
    assert!(twice
        .iter()
        .zip(&once)
        .any(|(a, b)| a[0] > b[0] || a[1] > b[1] || a[2] > b[2]));
    assert!(
        near_then_far
            .iter()
            .zip(&near)
            .zip(&base)
            .any(|((both, front), floor)| {
                (0..3).any(|i| both[i] > front[i] && front[i] > floor[i])
            }),
        "near particles must not write depth over later particles"
    );
    eprintln!(
        "{}: particle changed {changed} pixels; fully occluded below the lot floor",
        adapter.get_info().name
    );
    if let Some(error) = pollster::block_on(validation.pop()) {
        anyhow::bail!("{error}");
    }
    Ok(())
}
