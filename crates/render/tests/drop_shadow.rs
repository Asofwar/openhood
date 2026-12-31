//! Verify the sampled channel and destination blend on a synthetic surface.
use anyhow::Result;
use oh_formats::rcol::{Mesh, MeshPart, DROP_SHADOW_SHADER};
use oh_render::preview::{
    prepare_mesh, wgpu, CameraView, CascadeSettings, GpuMesh, Instance, InstanceBatch,
    InstanceBuffer, PixelLayout, PreparedTexture, PreviewRenderer, RenderTarget, SceneBatches,
    SceneInstances, SceneLight, SceneRenderer, StaticBatch,
};

fn triangle(shader: Option<u32>, offset: f32) -> Mesh {
    Mesh {
        positions: vec![[1., 0., 0.], [-0.6, 0.8, 0.], [-0.6, -0.8, 0.]],
        normals: vec![[0., 0., 1.]; 3],
        uvs: vec![[0.5; 2]; 3],
        indices: vec![0, 1, 2],
        parts: vec![MeshPart {
            name: 0,
            flags: 0,
            indices: 0..3,
            materials: Vec::new(),
            textures: Vec::new(),
        }],
        part_shaders: vec![shader],
        drop_shadow_offsets: vec![offset; 3],
        ..Default::default()
    }
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn atlas_modulates_the_visible_surface_without_writing_depth() -> Result<()> {
    let gpu = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(gpu.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let preview = PreviewRenderer::new(&device, &queue);
    let renderer = SceneRenderer::new(
        &device,
        &preview,
        CascadeSettings {
            resolution: 64,
            ..Default::default()
        },
    )?;
    let target = RenderTarget::new(&device, [1; 2]);
    let view = CameraView::look_at([0., 0., 2.], [0.; 3], 1., [0.1, 10.])?;
    let pixel = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 4,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let texture = |rgba: [u8; 4]| PreparedTexture {
        size: [1; 2],
        row_pitch: 4,
        layout: PixelLayout::Rgba8,
        data: rgba.to_vec(),
    };
    let images = preview.upload_images(
        &device,
        &queue,
        &[
            texture([212, 180, 128, 255]),
            texture([100, 0, 247, 0]),
            texture([255, 0, 0, 255]),
        ],
    );
    let surface = preview.upload(
        &device,
        &prepare_mesh(&triangle(None, 0.))?,
        &images,
        &[Some(0)],
    )?;
    let shadow = prepare_mesh(&triangle(Some(DROP_SHADOW_SHADER), 0.05))?;
    let mask = preview.upload(&device, &shadow, &images, &[Some(1)])?;
    let white = preview.upload(&device, &shadow, &images, &[Some(2)])?;
    let pending = preview.upload(&device, &shadow, &images, &[None])?;
    let mut stream = InstanceBuffer::new(&device, 2)?;
    stream.enable_billboards(&device)?;

    let draw = |mesh: &GpuMesh, depths: &[f32]| -> Result<[u8; 4]> {
        let transforms = depths
            .iter()
            .map(|&z| Instance::new([0., 0., z], 1., 0.))
            .collect::<Vec<_>>();
        let scene = SceneBatches {
            surfaces: &[StaticBatch {
                mesh: &surface,
                parts: None,
            }],
            objects: Some(SceneInstances {
                buffer: &stream,
                transforms: &transforms,
                batches: &[InstanceBatch {
                    mesh,
                    instances: 0..depths.len() as u32,
                    opacity: 1.,
                }],
                individual_draws: true,
            }),
        };
        renderer.draw(
            (&device, &queue),
            &preview,
            &target,
            &view,
            &scene,
            SceneLight {
                shadows: false,
                ..Default::default()
            },
        )?;
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            target.color.texture().as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &pixel,
                layout: Default::default(),
            },
            target.color.texture().size(),
        );
        encoder.map_buffer_on_submit(&pixel, wgpu::MapMode::Read, .., |result| result.unwrap());
        queue.submit([encoder.finish()]);
        device.poll(wgpu::PollType::wait_indefinitely())?;
        let rgba = *pixel
            .slice(..)
            .get_mapped_range()?
            .first_chunk::<4>()
            .unwrap();
        pixel.unmap();
        Ok(rgba)
    };

    let original = draw(&pending, &[0.25])?;
    assert!(original[0] > original[1] && original[1] > original[2] && original[2] > 0);
    assert_eq!(original, draw(&white, &[0.25])?);
    assert_eq!(original, draw(&mask, &[-0.25])?);
    let nearer = draw(&mask, &[0.25])?;
    let both = draw(&mask, &[0.25, 0.125])?;
    // All three vertices are exactly one unit from the triangle's centre.
    let factor = |z: f32| 100. / 255. + 0.05 + 0.01 * 1_f32.hypot(2. - z);
    for i in 0..4 {
        let first = f32::from(original[i]) * factor(0.25);
        assert!(
            (f32::from(nearer[i]) - first).abs() <= 1.,
            "{original:?} → {nearer:?}"
        );
        // The farther decal must still be visible after the nearer one.
        let second = f32::from(nearer[i]) * factor(0.125);
        assert!(
            (f32::from(both[i]) - second).abs() <= 1.,
            "{nearer:?} → {both:?}"
        );
    }
    // A part without an image has the linear colour of its material, else it is grey.
    // The sRGB texel 188 is half of the light.
    let colored = |color: Option<[f32; 3]>, texel: [u8; 4]| -> Result<[[u8; 4]; 2]> {
        let mut plain = triangle(None, 0.);
        plain.plain_colors = color.map(|color| (0, color)).into_iter().collect();
        let plain = prepare_mesh(&plain)?;
        let image = preview.upload_images(&device, &queue, &[texture(texel)]);
        Ok([
            draw(&preview.upload(&device, &plain, &images, &[None])?, &[0.25])?,
            draw(
                &preview.upload(&device, &plain, &image, &[Some(0)])?,
                &[0.25],
            )?,
        ])
    };
    for (color, texel) in [
        (None, [185, 193, 204, 255]),
        (Some([0.; 3]), [0, 0, 0, 255]),
        (Some([0., 0.5, 1.]), [0, 188, 255, 255]),
    ] {
        let [plain, mapped] = colored(color, texel)?;
        assert_eq!(plain, mapped, "{color:?}");
    }
    // An image counts more than the colour.
    let [plain, mapped] = colored(Some([1., 0., 0.]), [0, 255, 0, 255])?;
    assert!(
        plain[0] > plain[1] && mapped[0] < mapped[1],
        "{plain:?} {mapped:?}"
    );
    assert!(pollster::block_on(scope.pop()).is_none());
    Ok(())
}
