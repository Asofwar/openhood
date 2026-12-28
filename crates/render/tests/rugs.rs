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
        let pixels = buffer.slice(..).get_mapped_range()?.to_vec();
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
