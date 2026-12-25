//! Draws a synthetic plant: a bark triangle and one leaf card.
use anyhow::Result;
use oh_render::preview::{
    wgpu, CameraView, CascadeSettings, Instance, InstanceBuffer, PixelLayout, PlantDraw,
    PlantInstances, PlantMesh, PlantPart, PlantVertex, PreparedTexture, PreviewRenderer,
    RenderTarget, SceneBatches, SceneEffects, SceneLight, SceneRenderer,
};

const SIZE: u32 = 64;

fn corner(position: [f32; 3], corner: [f32; 2]) -> PlantVertex {
    PlantVertex {
        position,
        corner,
        normal: [0., 1., 0.],
        uv: [0.5; 2],
        color: [1.; 3],
    }
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn a_leaf_card_faces_the_camera_and_dissolves_by_its_threshold() -> Result<()> {
    let gpu = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(gpu.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let preview = PreviewRenderer::new(&device, &queue);
    let settings = CascadeSettings {
        resolution: 64,
        ..Default::default()
    };
    let renderer = SceneRenderer::new(&device, &preview, settings)?;
    let target = RenderTarget::new(&device, [SIZE; 2]);
    let texture = |rgba: [u8; 4]| {
        let data = PreparedTexture {
            size: [1; 2],
            row_pitch: 4,
            layout: PixelLayout::Rgba8,
            data: rgba.to_vec(),
        };
        preview.upload_image(&device, &queue, &data)
    };
    let card = [[1., 1.], [-1., 1.], [-1., -1.], [1., -1.]];
    let vertices: Vec<_> = card
        .map(|offset| corner([0.; 3], offset))
        .into_iter()
        .chain(
            [[-0.2, -0.2, -0.5], [0.2, -0.2, -0.5], [0., 0.2, -0.5]].map(|at| corner(at, [0.; 2])),
        )
        .collect();
    let mesh = PlantMesh::new(
        &device,
        &vertices,
        &[0, 1, 2, 0, 2, 3, 4, 5, 6],
        [
            Some(texture([200, 20, 20, 255])),
            Some(texture([20, 200, 20, 128])),
        ],
    )?;
    let buffer = InstanceBuffer::new_with_billboards(&device, 2)?;
    let pixels = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(SIZE * SIZE * 4),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    // Counts the pixels that the plant changed and reads the middle one.
    let draw = |eye: [f32; 3], threshold: f32, opacity: f32| -> Result<(usize, [u8; 3])> {
        let unit = [0., 0., 1., 1.];
        let transforms = [
            Instance::new([0.; 3], 1., 0.).with_billboard_frames(unit, unit, 0., threshold),
            Instance::new([0.; 3], 1., 0.),
        ];
        let part = |indices, bark, instance| PlantPart {
            indices,
            bark,
            instances: instance..instance + 1,
        };
        let parts = [part(0..6, false, 0), part(6..9, true, 1)];
        let draws = [PlantDraw {
            mesh: &mesh,
            parts: &parts,
            opacity,
            out_of_view: false,
        }];
        let effects = SceneEffects {
            plants: Some(PlantInstances {
                buffer: &buffer,
                transforms: &transforms,
                draws: &draws,
            }),
            ..Default::default()
        };
        let view = CameraView::look_at(eye, [0.; 3], 1., [0.1, 20.])?;
        renderer.draw_with_effects(
            (&device, &queue),
            &preview,
            &target,
            (&view, 0., None, None),
            &SceneBatches::default(),
            (SceneLight::default(), effects),
        )?;
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            target.color.texture().as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &pixels,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(SIZE * 4),
                    rows_per_image: None,
                },
            },
            target.color.texture().size(),
        );
        encoder.map_buffer_on_submit(&pixels, wgpu::MapMode::Read, .., |result| result.unwrap());
        queue.submit([encoder.finish()]);
        device.poll(wgpu::PollType::wait_indefinitely())?;
        let image: Vec<[u8; 3]> = pixels
            .slice(..)
            .get_mapped_range()?
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&[red, green, blue, _]| [red, green, blue])
            .collect();
        pixels.unmap();
        let covered = image.iter().filter(|&&pixel| pixel != image[0]).count();
        Ok((covered, image[(SIZE * SIZE / 2 + SIZE / 2) as usize]))
    };

    let (front, leaf) = draw([0., 0., 6.], 0.33, 1.)?;
    let (side, _) = draw([6., 0., 0.], 0.33, 1.)?;
    assert!(front > 200, "{front}");
    assert_eq!(front, side, "the card turns with the camera");
    assert!(leaf[1] > leaf[0], "{leaf:?}");
    let (bark, trunk) = draw([0., 0., 6.], 0.9, 1.)?;
    assert!(bark > 0 && bark < front / 4, "{bark} of {front}");
    assert!(trunk[0] > trunk[1], "{trunk:?}");
    let (_, faded) = draw([0., 0., 6.], 0.33, 0.5)?;
    assert!(faded[1] < leaf[1] && faded[1] > faded[0], "{faded:?}");
    assert_eq!(draw([0., 0., 6.], 0.33, 0.)?.0, 0);
    assert!(pollster::block_on(scope.pop()).is_none());
    Ok(())
}
