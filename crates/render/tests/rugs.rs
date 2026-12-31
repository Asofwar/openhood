//! A rug has the height of the floor under it.
use anyhow::Result;
use oh_formats::rcol::{Mesh, MeshPart, RUG_SHADER};
use oh_render::preview::{
    prepare_mesh, wgpu, CameraView, CascadeSettings, Instance, InstanceBatch, InstanceBuffer,
    PixelLayout, PreparedTexture, PreviewRenderer, RenderTarget, SceneBatches, SceneInstances,
    SceneLight, SceneRenderer, StaticBatch,
};

const SIZE: [u32; 2] = [320, 180];

/// A level rectangle, cut into triangles from its first corner.
fn plate(corners: [[f32; 2]; 4], height: f32, shader: Option<u32>) -> Mesh {
    Mesh {
        positions: corners.map(|[x, z]| [x, height, z]).to_vec(),
        normals: vec![[0., 1., 0.]; 4],
        uvs: vec![[0.5; 2]; 4],
        indices: vec![0, 1, 2, 0, 2, 3],
        parts: vec![MeshPart {
            name: 0,
            flags: 0,
            indices: 0..6,
            materials: Vec::new(),
            textures: Vec::new(),
        }],
        part_shaders: vec![shader],
        ..Default::default()
    }
}

fn read_pixels(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    target: &RenderTarget,
) -> Result<Vec<u8>> {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(SIZE[0] * SIZE[1] * 4),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let texture = target.color.texture();
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                bytes_per_row: Some(SIZE[0] * 4),
                ..Default::default()
            },
        },
        texture.size(),
    );
    encoder.map_buffer_on_submit(&buffer, wgpu::MapMode::Read, .., |r| r.unwrap());
    queue.submit([encoder.finish()]);
    device.poll(wgpu::PollType::wait_indefinitely())?;
    Ok(buffer.slice(..).get_mapped_range()?.to_vec())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn a_rug_covers_the_floor_in_its_plane() -> Result<()> {
    let gpu = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(gpu.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let preview = PreviewRenderer::new(&device, &queue);
    let settings = CascadeSettings {
        resolution: 64,
        ..Default::default()
    };
    let renderer = SceneRenderer::new(&device, &preview, settings)?;
    let target = RenderTarget::new(&device, SIZE);
    let image = |color: [u8; 4]| PreparedTexture {
        size: [1; 2],
        row_pitch: 4,
        layout: PixelLayout::Rgba8,
        data: color.to_vec(),
    };
    let images = preview.upload_images(
        &device,
        &queue,
        &[image([255, 0, 0, 255]), image([0, 255, 0, 255])],
    );
    const HEIGHT: f32 = 14.37;
    let floor = plate([[-9., -9.], [-9., 9.], [9., 9.], [9., -9.]], HEIGHT, None);
    let floor = preview.upload(&device, &prepare_mesh(&floor)?, &images, &[Some(0)])?;
    let view = CameraView::look_at(
        [3.1, 19.6, 6.3],
        [0.2, HEIGHT, -0.3],
        16. / 9.,
        [0.25, 3000.],
    )?;
    let covered = |shader, floor: &[StaticBatch<'_>], billboards| -> Result<usize> {
        let rug = plate(
            [[-1.4, -1.1], [-1.4, 1.1], [1.4, 1.1], [1.4, -1.1]],
            0.,
            shader,
        );
        let rug = preview.upload(&device, &prepare_mesh(&rug)?, &images, &[Some(1)])?;
        let mut buffer = InstanceBuffer::new(&device, 1)?;
        if billboards {
            buffer.enable_billboards(&device)?;
        }
        let batches = [InstanceBatch {
            mesh: &rug,
            instances: 0..1,
            opacity: 1.,
        }];
        let scene = SceneBatches {
            surfaces: floor,
            objects: Some(SceneInstances {
                buffer: &buffer,
                transforms: &[Instance::new([0.3, HEIGHT, -0.2], 1., 0.4)],
                batches: &batches,
                individual_draws: false,
            }),
        };
        let light = SceneLight {
            shadows: false,
            ..Default::default()
        };
        renderer.draw((&device, &queue), &preview, &target, &view, &scene, light)?;
        let pixels = read_pixels(&device, &queue, &target)?;
        Ok(pixels
            .chunks(4)
            .filter(|p| p[1] > 100 && p[0] < 100)
            .count())
    };
    let floor = [StaticBatch {
        mesh: &floor,
        parts: None,
    }];
    let rug = Some(RUG_SHADER);
    let whole = covered(rug, &[], false)?;
    assert!(whole > 2000, "{whole}");
    // Another surface at this height loses a part of its pixels to the floor.
    assert!(covered(None, &floor, false)? < whole);
    for billboards in [false, true] {
        assert_eq!(covered(rug, &floor, billboards)?, whole, "{billboards}");
    }
    Ok(())
}

/// Two rugs that cross on one floor, each in a colour of its own. The one with
/// the higher layer covers the other completely, in whatever order the draws
/// come, from above and from a flat angle, near and far.
#[test]
#[ignore = "requires a local wgpu adapter"]
fn the_rug_that_was_laid_later_covers_the_other() -> Result<()> {
    let gpu = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(gpu.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let preview = PreviewRenderer::new(&device, &queue);
    let settings = CascadeSettings {
        resolution: 64,
        ..Default::default()
    };
    let renderer = SceneRenderer::new(&device, &preview, settings)?;
    let target = RenderTarget::new(&device, SIZE);
    let image = |color: [u8; 4]| PreparedTexture {
        size: [1; 2],
        row_pitch: 4,
        layout: PixelLayout::Rgba8,
        data: color.to_vec(),
    };
    let images = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]].map(image);
    let images = preview.upload_images(&device, &queue, &images);
    const HEIGHT: f32 = 14.37;
    // A lot of 64 tiles, with the rugs far from the origin.
    let floor = plate([[0., 0.], [0., 64.], [64., 64.], [64., 0.]], HEIGHT, None);
    let floor = preview.upload(&device, &prepare_mesh(&floor)?, &images, &[Some(0)])?;
    let rug = |half: [f32; 2], image| {
        let [x, z] = half;
        let corners = [[-x, -z], [-x, z], [x, z], [x, -z]];
        let mesh = prepare_mesh(&plate(corners, 0., Some(RUG_SHADER)))?;
        preview.upload(&device, &mesh, &images, &[Some(image)])
    };
    let rugs = [rug([2.3, 1.1], 1)?, rug([1.2, 2.4], 2)?];
    let at = [41.3, HEIGHT, 37.8];
    // Green and blue pixels of the rugs with these layers.
    let count = |view: &CameraView, layers: [Option<u16>; 2], billboards| -> Result<[usize; 2]> {
        let mut buffer = InstanceBuffer::new(&device, 2)?;
        if billboards {
            buffer.enable_billboards(&device)?;
        }
        let yaws = [0.4, 0.75];
        let transforms: [_; 2] = std::array::from_fn(|i| {
            Instance::new(at, 1., yaws[i]).with_rug_layer(layers[i].unwrap_or(0))
        });
        let batches: Vec<_> = (0..2)
            .filter(|&i| layers[i].is_some())
            .map(|i| InstanceBatch {
                mesh: &rugs[i],
                instances: i as u32..i as u32 + 1,
                opacity: 1.,
            })
            .collect();
        let surfaces = [StaticBatch {
            mesh: &floor,
            parts: None,
        }];
        let scene = SceneBatches {
            surfaces: &surfaces,
            objects: Some(SceneInstances {
                buffer: &buffer,
                transforms: &transforms,
                batches: &batches,
                individual_draws: false,
            }),
        };
        let light = SceneLight {
            shadows: false,
            ..Default::default()
        };
        renderer.draw((&device, &queue), &preview, &target, view, &scene, light)?;
        let pixels = read_pixels(&device, &queue, &target)?;
        let of = |channel: usize| {
            let other = 3 - channel;
            let seen = |p: &&[u8]| p[channel] > 60 && p[0] < 60 && p[other] < 60;
            pixels.chunks(4).filter(seen).count()
        };
        Ok([of(1), of(2)])
    };
    // Seen from above and from a flat angle, near and far.
    let mut mixed = 0;
    for (name, offset) in [
        ("above, near", [0.3, 6., 0.9]),
        ("above, far", [2., 45., 6.]),
        ("flat, near", [4.6, 1.1, 3.1]),
        ("flat, far", [30., 6., 22.]),
    ] {
        let eye = std::array::from_fn(|i| at[i] + offset[i]);
        let view = CameraView::look_at(eye, at, 16. / 9., [0.25, 3000.])?;
        // On one layer the second rug loses pixels to the first.
        let alone = count(&view, [None, Some(0)], false)?[1];
        mixed += usize::from(count(&view, [Some(0); 2], false)?[1] < alone);
        for billboards in [false, true] {
            // Nothing covers the upper rug: it has all pixels it has alone.
            for layers in [[0, 1], [1, 0], [2, 1], [5, 6]] {
                let upper = usize::from(layers[1] > layers[0]);
                let mut alone = [None; 2];
                alone[upper] = Some(layers[upper]);
                let alone = count(&view, alone, billboards)?[upper];
                assert!(alone > 30, "{name}: {alone}");
                let both = count(&view, layers.map(Some), billboards)?;
                assert_eq!(both[upper], alone, "{name} {layers:?} {billboards}");
                assert!(both[1 - upper] > 0, "{name} {layers:?} {billboards}");
            }
        }
    }
    assert_eq!(mixed, 4);
    Ok(())
}
