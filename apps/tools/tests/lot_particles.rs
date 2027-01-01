mod support;

use anyhow::{Context, Result};
use oh_render::{
    preview::{
        wgpu, CameraView, CascadeSettings, ParticleAlign, ParticleBlend, ParticlePass,
        ParticleSprite, ParticleVelocityBasis, PixelLayout, PreparedTexture, PreviewRenderer,
        RenderTarget, SceneBatches, SceneLight, SceneRenderer, StaticBatch,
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
    let mut render_lit = |heights: &[f32], light: Option<[f32; 3]>| -> Result<Vec<[u8; 4]>> {
        let sprites: Vec<_> = heights
            .iter()
            .map(|&height| ParticleSprite {
                reflected: true,
                key,
                batch_id: -1,
                blend: ParticleBlend::Additive,
                ribbon: None,
                position: [2., height, 2.],
                size: [0.5; 2],
                rotation: 0.,
                velocity_basis: None,
                light,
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
    let mut render = |heights: &[f32]| render_lit(heights, None);
    let base = render(&[])?;
    assert_eq!(render(&[-0.5])?, base);
    let once = render(&[0.5])?;
    let twice = render(&[0.5, 0.5])?;
    let near = render(&[1.])?;
    let near_then_far = render(&[1., 0.5])?;
    let green = render_lit(&[0.5], Some([0., 1., 0.]))?;
    for ((pixel, floor), unlit) in green.iter().zip(&base).zip(&once) {
        assert_eq!(*pixel, [floor[0], unlit[1], floor[2], unlit[3]]);
    }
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
    // Exercise row 11773's fixed atlas frame and native velocity geometry using the
    // original image. This compares GPU silhouettes independently of scene lighting.
    let mut source = oh_assets::swarm::load_particle_effect(&vfs, "ep10PoolWaterfallModern")?
        .context("missing pool waterfall")?;
    let emitter = &source.effect.emitters[0];
    assert_eq!(
        (
            emitter.align_mode,
            emitter.first_frame,
            emitter.texture_tiles
        ),
        (5, 3, [4, 2])
    );
    let original = source
        .textures
        .remove(&emitter.draw.primary)
        .context("missing waterfall atlas")?;
    assert_eq!(original.key, "00B2D882:00000000:258D44D0573757FF".parse()?);
    let key = (
        original.key.type_id,
        original.key.group,
        original.key.instance,
    );
    let texture = PreparedTexture {
        data: original.rgba8,
        size: original.dimensions,
        row_pitch: original.dimensions[0] * 4,
        layout: PixelLayout::Rgba8,
    };
    let waterfall_images = BTreeMap::from([(key, texture)]);
    let mut silhouette = |speed| -> Result<(usize, usize)> {
        let sprite = ParticleSprite {
            reflected: true,
            key,
            batch_id: -1,
            blend: ParticleBlend::Additive,
            ribbon: None,
            position: [2., 0.5, 2.],
            size: [0.5; 2],
            rotation: 0.,
            light: None,
            velocity_basis: Some(ParticleVelocityBasis {
                align: ParticleAlign::Fixed,
                axes: [[1., 0., 0.], [0., 0., 1.]],
                velocity: [speed, 0., 0.],
                stretch: emitter.velocity_stretch,
            }),
            uv: [0.75, 0., 1., 0.5],
            color: [1.; 4],
        };
        particles.prepare(&device, &queue, &camera, &[sprite], &waterfall_images)?;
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
        let frame = support::read_texture(&device, &queue, target.color.texture())?;
        let mut bounds: Option<([usize; 2], [usize; 2])> = None;
        for (index, (a, b)) in frame.iter().zip(&base).enumerate() {
            if a[..3] == b[..3] {
                continue;
            }
            let p = [index % 65, index / 65];
            let (min, max) = bounds.get_or_insert((p, p));
            for i in 0..2 {
                min[i] = min[i].min(p[i]);
                max[i] = max[i].max(p[i]);
            }
        }
        let (min, max) = bounds.context("original waterfall atlas produced no fragments")?;
        Ok((max[0] - min[0] + 1, max[1] - min[1] + 1))
    };
    let rest = silhouette(emitter.velocity_stretch)?;
    let moving = silhouette(3. * emitter.velocity_stretch)?;
    assert!(
        moving.0 >= rest.0 * 2 && rest.1.abs_diff(moving.1) <= 1,
        "native waterfall atlas projected {rest:?} then {moving:?}"
    );
    eprintln!("original waterfall atlas frame 3, GPU bounds {rest:?} then {moving:?}");
    // Drawing the same atlas through two blend equations must not merge
    // the batches. An opaque strip hides earlier sprites but accepts later ones.
    let white = BTreeMap::from([(
        (0, 0, 1),
        PreparedTexture {
            data: vec![255; 4],
            size: [1; 2],
            row_pitch: 4,
            layout: PixelLayout::Rgba8,
        },
    )]);
    let mixed = |strip_first: bool, particles: &mut ParticlePass| -> Result<[u8; 4]> {
        let marker = ParticleSprite {
            reflected: true,
            key: (0, 0, 1),
            batch_id: -1,
            position: [2., 0.5, 2.],
            size: [1.; 2],
            rotation: 0.,
            velocity_basis: None,
            light: None,
            color: [0., 1., 0., 1.],
            uv: [0., 0., 1., 1.],
            blend: ParticleBlend::Additive,
            ribbon: None,
        };
        let strip = ParticleSprite {
            reflected: true,
            key: marker.key,
            batch_id: marker.batch_id,
            position: marker.position,
            size: [0.; 2],
            rotation: 0.,
            velocity_basis: None,
            light: None,
            color: [0.; 4],
            uv: marker.uv,
            blend: ParticleBlend::Alpha,
            ribbon: Some(
                [[1., 0.5, 1.], [1., 0.5, 3.], [3., 0.5, 1.], [3., 0.5, 3.]]
                    .map(|position| (position, [1., 0., 0., 1.])),
            ),
        };
        let sprites = if strip_first {
            [strip, marker]
        } else {
            [marker, strip]
        };
        particles.prepare(&device, &queue, &camera, &sprites, &white)?;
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
                Some(particles),
            ),
        )?;
        let pixels = support::read_texture(&device, &queue, target.color.texture())?;
        Ok(pixels[32 * 65 + 32])
    };
    let covered = mixed(false, &mut particles)?;
    let exposed = mixed(true, &mut particles)?;
    assert_eq!(covered[..3], [255, 0, 0]);
    assert_eq!(exposed[..3], [255, 255, 0]);
    if let Some(error) = pollster::block_on(validation.pop()) {
        anyhow::bail!("{error}");
    }
    Ok(())
}
