mod support;

use anyhow::Result;
use oh_render::{
    preview::{
        wgpu, CameraView, CascadeSettings, InteriorSurfaceLightMap, PixelLayout, PreparedTexture,
        PreviewRenderer, RenderTarget, RoofAoMap, SceneBatches, SceneLight, SceneRenderer,
        StaticBatch,
    },
    terrain::TerrainGrid,
};

#[test]
#[ignore = "requires a local wgpu adapter"]
fn room_ambient_and_roof_occlusion_affect_only_their_own_surfaces() -> Result<()> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let errors = device.push_error_scope(wgpu::ErrorFilter::Validation);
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
    let camera = CameraView::look_at([2., 8., 2.], [2., 0., 2.], 1., [0.1, 100.])?;
    let floor = TerrainGrid::new([2, 1], 2., &[0.; 6])?.mesh(1)?;
    let pixel = |rgba: [u8; 4]| PreparedTexture {
        size: [1; 2],
        row_pitch: 4,
        layout: PixelLayout::Rgba8,
        data: rgba.to_vec(),
    };
    let materials = preview.upload_images(&device, &queue, &[pixel([255; 4])]);
    let mut mesh = preview.upload(&device, &floor, &materials, &[Some(0), Some(0)])?;
    let draw = |mesh: &_| -> Result<Vec<[u8; 4]>> {
        let surfaces = [StaticBatch { mesh, parts: None }];
        renderer.draw(
            (&device, &queue),
            &preview,
            &target,
            &camera,
            &SceneBatches {
                surfaces: &surfaces,
                objects: None,
            },
            SceneLight {
                shadows: false,
                ..Default::default()
            },
        )?;
        support::read_texture(&device, &queue, target.color.texture())
    };
    let baseline = draw(&mesh)?;
    let image = preview.upload_baked_lot_image(&device, &queue, &pixel([64, 0, 0, 128]));
    preview.set_interior_light_maps(
        &device,
        &mut mesh,
        &[
            Some(InteriorSurfaceLightMap {
                image: &image,
                uv_planes: [[0.5, 0., 0., 0.], [0., 0., 0.5, 0.]],
                ambient: [0., 0., 0.5],
            }),
            None,
        ],
    )?;
    let after = draw(&mesh)?;
    assert!(preview.upload_roof_ao(&device, &queue, 2, &[255]).is_err());
    let occlusion = preview.upload_roof_ao(&device, &queue, 2, &[0; 4])?;
    preview.set_roof_ao_maps(
        &device,
        &mut mesh,
        &[
            None,
            Some(RoofAoMap {
                image: &occlusion,
                uv_planes: [[0.5, 0., 0., 0.], [0., 0., 0.5, 0.]],
            }),
        ],
    )?;
    let roof = draw(&mesh)?;
    let wall_map = preview.upload_surface_ao(&device, &queue, [2, 1], &[0; 2])?;
    let projected = |image| RoofAoMap {
        image,
        uv_planes: [[0.; 4]; 2],
    };
    // Refuse overlapping materials without disturbing the already bound roof.
    assert!(preview
        .set_wall_ao_maps(&device, &mut mesh, &[None, Some(projected(&wall_map))])
        .is_err());
    preview.set_roof_ao_maps(&device, &mut mesh, &[None, None])?;
    preview.set_wall_ao_maps(&device, &mut mesh, &[None, Some(projected(&wall_map))])?;
    let wall = draw(&mesh)?;
    preview.set_wall_ao_maps(&device, &mut mesh, &[None, None])?;
    preview.set_ceiling_light_maps(&device, &mut mesh, &[None, Some(projected(&image))])?;
    let ceiling = draw(&mesh)?;
    if let Some(error) = pollster::block_on(errors.pop()) {
        anyhow::bail!("{error}");
    }
    // A white floor samples linear red 64/255 and blue (128/255)*0.5 before gamma.
    let expected = (255.0_f32 * (64.0_f32 / 255.0).powf(1. / 2.2)).round() as u8;
    let mut lit = 0;
    let mut neighboring = 0;
    for (index, ((before, actual), roof_pixel)) in baseline.iter().zip(after).zip(roof).enumerate()
    {
        if *before != actual {
            assert!(
                actual[0].abs_diff(expected) <= 1
                    && actual[1] == 0
                    && actual[2].abs_diff(expected) <= 1,
                "{actual:?}"
            );
            assert_eq!(roof_pixel, actual, "binding roof map changed room lighting");
            assert_eq!(wall[index], actual);
            assert_eq!(ceiling[index], actual);
            lit += 1;
        } else if before[0] == before[1] && before[1] == before[2] && before[0] > 128 {
            assert_eq!(
                &roof_pixel[..3],
                &[0, 0, 0],
                "R8 roof occlusion had no effect"
            );
            let half = (f32::from(before[0]) * 0.5_f32.powf(1. / 2.2)).round() as u8;
            assert!(
                wall[index][..3]
                    .iter()
                    .all(|channel| channel.abs_diff(half) <= 1),
                "black wall AO must preserve half linear diffuse: {:?}",
                wall[index]
            );
            assert!(
                ceiling[index][0].abs_diff(expected) <= 1 && ceiling[index][1..] == [0, 0, 0],
                "ceiling must ignore light map alpha and return zero alpha: {:?}",
                ceiling[index]
            );
            neighboring += 1;
        }
    }
    assert!(
        lit > 20 && neighboring > 20,
        "{lit} lit, {neighboring} neighboring floor pixels"
    );
    Ok(())
}
