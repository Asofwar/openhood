//! A mirror that shows the scene in front of it.
use anyhow::{Context, Result};
use glam::Vec3;
use oh_formats::rcol::{Mesh, MeshPart};
use oh_render::preview::{
    mirror_view, prepare_mesh, wgpu, CameraView, CascadeSettings, GammaCurve, GlassSight, GpuMesh,
    MirrorGlass, ParticleBlend, ParticlePass, ParticleSprite, PixelLayout, PreparedCube,
    PreparedTexture, PreviewRenderer, RenderTarget, SceneBatches, SceneEffects, SceneLight,
    SceneMirror, SceneRenderer, StaticBatch,
};

use std::collections::BTreeMap;

const SIDE: u32 = 8;

fn texel(rgba: [u8; 4]) -> PreparedTexture {
    PreparedTexture {
        size: [1; 2],
        row_pitch: 4,
        layout: PixelLayout::Rgba8,
        data: rgba.to_vec(),
    }
}

/// Glass at the origin, a green wall behind it and a red one behind the
/// camera, which covers only the right side of the room.
fn room() -> Mesh {
    let plane = |left: f32, z: f32| [[left, -9., z], [9., -9., z], [9., 9., z], [left, 9., z]];
    let part = |indices| MeshPart {
        name: 0,
        flags: 0,
        indices,
        materials: Vec::new(),
        textures: Vec::new(),
    };
    Mesh {
        positions: [plane(-9., 0.), plane(-9., -1.), plane(0.5, 6.)].concat(),
        normals: [[[0., 0., 1.]; 8].as_slice(), &[[0., 0., -1.]; 4]].concat(),
        uvs: vec![[0.5; 2]; 12],
        indices: (0..3)
            .flat_map(|i| [0, 1, 2, 0, 2, 3].map(|corner| i * 4 + corner))
            .collect(),
        parts: vec![part(0..6), part(6..12), part(12..18)],
        part_shaders: vec![None; 3],
        ..Default::default()
    }
}

type Row = Vec<[u8; 4]>;

const SPRITE: (u32, u32, u64) = (0, 0, 1);

const GLASS: MirrorGlass = MirrorGlass {
    center: Vec3::ZERO,
    normal: Vec3::Z,
    radius: 9.,
};

fn upload_room(
    (device, queue): (&wgpu::Device, &wgpu::Queue),
    preview: &PreviewRenderer,
) -> Result<GpuMesh> {
    let walls = [texel([0, 255, 0, 255]), texel([255, 0, 0, 255])];
    let images = preview.upload_images(device, queue, &walls);
    let mut mesh = preview.upload(
        device,
        &prepare_mesh(&room())?,
        &images,
        &[None, Some(0), Some(1)],
    )?;
    let blue = PreparedCube {
        faces: std::array::from_fn(|_| vec![texel([0, 0, 255, 255])]),
    };
    mesh.set_mirror_parts(&[0], Some(preview.upload_cube(device, queue, &blue)?))?;
    Ok(mesh)
}

/// The middle rows of two pictures: what a camera in front of the glass sees,
/// and what one sees that looks straight at the wall from the glass. The first
/// piece of `glass` takes the picture that all of them need.
fn middle_rows(curve: Option<f32>, glass: &[(MirrorGlass, f32)]) -> Result<[Row; 2]> {
    rows_with_sprite(curve, glass, None)
}

fn rows_with_sprite(
    curve: Option<f32>,
    glass: &[(MirrorGlass, f32)],
    sprite: Option<&dyn Fn() -> ParticleSprite>,
) -> Result<[Row; 2]> {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    // `WGPU_BACKEND` chooses the driver path, as in the game.
    descriptor.backends = wgpu::Backends::from_env().unwrap_or(descriptor.backends);
    let gpu = wgpu::Instance::new(descriptor);
    let adapter = pollster::block_on(gpu.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let preview = PreviewRenderer::new(&device, &queue);
    let renderer = SceneRenderer::new(&device, &preview, CascadeSettings::default())?;
    let mesh = upload_room((&device, &queue), &preview)?;
    let surfaces = [StaticBatch {
        mesh: &mesh,
        parts: None,
    }];
    let scene = SceneBatches {
        surfaces: &surfaces,
        objects: None,
    };
    let view = |eye, target| -> Result<CameraView> {
        let camera = CameraView::look_at(eye, target, 1., [0.1, 50.])?;
        Ok(match curve {
            Some(curve) => camera.with_gamma_curve(GammaCurve::new([curve; 3])?),
            None => camera,
        })
    };
    let camera = view([0., 0., 4.], [0.; 3])?;
    let direct_camera = view([0., 0., 0.5], [0., 0., 6.])?;
    let [picture, target, direct] = [(); 3].map(|()| RenderTarget::new(&device, [SIDE; 2]));
    let light = SceneLight {
        shadows: false,
        ..Default::default()
    };
    let sprites: Vec<_> = sprite.iter().map(|sprite| sprite()).collect();
    let images = BTreeMap::from([(SPRITE, texel([255; 4]))]);
    let [mut particles, mut direct_particles] = [(); 2].map(|()| ParticlePass::new(&device));
    particles.prepare(&device, &queue, &camera, &sprites, &images)?;
    direct_particles.prepare(&device, &queue, &direct_camera, &sprites, &images)?;
    particles.keep_for_mirrors(sprites);
    let draw = |target: &RenderTarget, camera: &CameraView, effects: SceneEffects<'_>| {
        renderer.draw_with_effects(
            (&device, &queue),
            &preview,
            target,
            (camera, 0., None, None),
            &scene,
            (light, effects),
        )
    };
    let pieces: Vec<_> = glass.iter().map(|(glass, _)| *glass).collect();
    let reflected = mirror_view(&camera, &pieces, 15.).context("the glass is seen")?;
    let sprites = particles.reflected(&device, &reflected)?;
    let effects = SceneEffects {
        reflected_particles: sprites.as_ref(),
        ..Default::default()
    };
    draw(&picture, &reflected, effects)?;
    let mirrors: Vec<_> = glass
        .iter()
        .map(|&(glass, probe_share)| SceneMirror {
            picture: &picture,
            glass,
            probe_share,
        })
        .collect();
    let effects = SceneEffects {
        mirrors: &mirrors,
        particles: Some(&particles),
        ..Default::default()
    };
    draw(&target, &camera, effects)?;
    let effects = SceneEffects {
        particles: Some(&direct_particles),
        ..Default::default()
    };
    draw(&direct, &direct_camera, effects)?;
    if let Some(error) = pollster::block_on(scope.pop()) {
        anyhow::bail!("{error}");
    }
    Ok([
        read_middle_row(&device, &queue, &target)?,
        read_middle_row(&device, &queue, &direct)?,
    ])
}

fn read_middle_row(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    target: &RenderTarget,
) -> Result<Row> {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(256 * SIDE),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        target.color.texture().as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                bytes_per_row: Some(256),
                ..Default::default()
            },
        },
        target.color.texture().size(),
    );
    encoder.map_buffer_on_submit(&buffer, wgpu::MapMode::Read, .., |mapped| mapped.unwrap());
    queue.submit([encoder.finish()]);
    device.poll(wgpu::PollType::wait_indefinitely())?;
    let row = (SIDE / 2 * 256) as usize;
    let bytes = buffer.slice(..).get_mapped_range()?;
    Ok(bytemuck::cast_slice(&bytes[row..row + 4 * SIDE as usize]).to_vec())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn a_mirror_shows_what_stands_behind_the_camera() -> Result<()> {
    for curve in [None, Some(1.)] {
        let [row, direct] = middle_rows(curve, &[(GLASS, 0.)])?;
        let [empty, .., wall] = row[..] else {
            unreachable!()
        };
        // The wall stands on the right, and nothing from behind the glass shows.
        assert!(wall[0] > 60 && wall[1] < 20 && wall[2] < 20, "{row:?}");
        assert!(empty[..3].iter().all(|&c| c < 80), "{row:?}");
        // The curve is applied once: the glass shows the wall and the empty
        // side as a direct view does, with the sides swapped.
        for (seen, plain) in [(wall, &direct[0]), (empty, &direct[SIDE as usize - 1])] {
            let same = seen.iter().zip(plain).all(|(a, b)| a.abs_diff(*b) <= 2);
            assert!(same, "{curve:?}: glass {row:?}, direct {direct:?}");
        }
        assert!(row.iter().all(|pixel| pixel[3] == 255), "{row:?}");
    }
    let [probe, _] = middle_rows(None, &[(GLASS, 1.)])?;
    assert!(
        probe.iter().all(|pixel| *pixel == [0, 0, 255, 255]),
        "{probe:?}"
    );
    Ok(())
}

/// A sprite hangs behind the camera, before the empty side of the room.
#[test]
#[ignore = "requires a local wgpu adapter"]
fn a_mirror_shows_the_sprites_behind_the_camera() -> Result<()> {
    let sprite = |reflected| {
        move || ParticleSprite {
            reflected,
            key: SPRITE,
            batch_id: -1,
            position: [-5., 0., 5.],
            size: [8.; 2],
            rotation: 0.,
            velocity_basis: None,
            uv: [0., 0., 1., 1.],
            color: [0.1, 0.2, 0.9, 1.],
            light: None,
            blend: ParticleBlend::Alpha,
            ribbon: None,
        }
    };
    for curve in [None, Some(1.)] {
        let glass = [(GLASS, 0.)];
        let [plain, _] = middle_rows(curve, &glass)?;
        let [row, direct] = rows_with_sprite(curve, &glass, Some(&sprite(true)))?;
        let (seen, straight) = (row[0], direct[SIDE as usize - 1]);
        assert!(seen[2] > 200 && seen[0] < 120, "{row:?}");
        let same = seen.iter().zip(straight).all(|(a, b)| a.abs_diff(b) <= 2);
        assert!(same, "{curve:?}: glass {row:?}, direct {direct:?}");
        // The wall beside it stays.
        assert_eq!(row[SIDE as usize - 1], plain[SIDE as usize - 1]);
        let [left_out, _] = rows_with_sprite(curve, &glass, Some(&sprite(false)))?;
        assert_eq!(left_out, plain);
    }
    Ok(())
}

/// Two pieces of glass in one plane share a picture, and each of them has its
/// own share of the probe. The rest of the plane keeps the probe.
#[test]
#[ignore = "requires a local wgpu adapter"]
fn each_piece_of_glass_shows_its_own_part_of_the_picture() -> Result<()> {
    // The picture is 3.3 metres wide at the glass, so a pixel has 0.41 metres.
    let piece = |x: f32| MirrorGlass {
        center: Vec3::new(x, 0., 0.),
        radius: 0.3,
        ..GLASS
    };
    let [whole, _] = middle_rows(None, &[(GLASS, 0.)])?;
    let [row, _] = middle_rows(None, &[(piece(0.62), 0.), (piece(1.45), 1.)])?;
    let blue = [0, 0, 255, 255];
    assert_ne!(whole[5], blue, "{whole:?}");
    assert_eq!(row[5], whole[5], "{row:?}");
    for (pixel, seen) in row.iter().enumerate().filter(|(pixel, _)| *pixel != 5) {
        assert_eq!(*seen, blue, "pixel {pixel} of {row:?}");
    }
    Ok(())
}

/// Two pieces of glass seen past the red wall: it stands before one of them.
#[test]
#[ignore = "requires a local wgpu adapter"]
fn glass_behind_a_wall_is_hidden() -> Result<()> {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    // `WGPU_BACKEND` chooses the driver path, as in the game.
    descriptor.backends = wgpu::Backends::from_env().unwrap_or(descriptor.backends);
    let gpu = wgpu::Instance::new(descriptor);
    let adapter = pollster::block_on(gpu.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let preview = PreviewRenderer::new(&device, &queue);
    let renderer = SceneRenderer::new(&device, &preview, CascadeSettings::default())?;
    let mesh = upload_room((&device, &queue), &preview)?;
    let target = RenderTarget::new(&device, [64; 2]);
    let piece = |x: f32| MirrorGlass {
        center: Vec3::new(x, 0., 0.),
        radius: 0.6,
        ..GLASS
    };
    let (covered, open) = (piece(3.), piece(-5.2));
    let hidden = |eye: [f32; 3], at: [f32; 3]| -> Result<Vec<MirrorGlass>> {
        let sight = GlassSight::new(&device, vec![covered, open]).context("there is glass")?;
        assert!(!sight.is_asked() && sight.hidden().is_none());
        renderer.draw_with_effects(
            (&device, &queue),
            &preview,
            &target,
            (
                &CameraView::look_at(eye, at, 1., [0.1, 50.])?,
                0.,
                None,
                None,
            ),
            &SceneBatches {
                surfaces: &[StaticBatch {
                    mesh: &mesh,
                    parts: None,
                }],
                objects: None,
            },
            (
                SceneLight::default(),
                SceneEffects {
                    sight: Some(&sight),
                    ..Default::default()
                },
            ),
        )?;
        assert!(sight.is_asked());
        device.poll(wgpu::PollType::wait_indefinitely())?;
        sight.hidden().context("the answer has come")
    };
    let past_the_wall = hidden([3., 0., 10.], [-0.6, 0., 0.])?;
    let before_the_wall = hidden([3., 0., 5.9], [3., 0., 0.])?;
    let turned_away = hidden([-1., 0., 5.9], [-1., 0., 9.])?;
    assert!(GlassSight::new(&device, Vec::new()).is_none());
    if let Some(error) = pollster::block_on(scope.pop()) {
        anyhow::bail!("{error}");
    }
    assert_eq!(past_the_wall, [covered]);
    // The far piece is out of this picture.
    assert_eq!(before_the_wall, [open]);
    assert_eq!(turned_away, [covered, open]);
    Ok(())
}
