use oh_dbpf::Tgi;
use oh_render::{
    character_material::{Compositor, Layer, Map, MaterialSlot, Recipe, SkippedLayer},
    preview::{wgpu, PixelLayout, PreparedTexture, PreviewRenderer},
};

#[test]
#[ignore = "requires a local wgpu adapter"]
fn composed_layers_match_a_linear_light_reference() -> anyhow::Result<()> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))?;
    let bc = adapter.features() & wgpu::Features::TEXTURE_COMPRESSION_BC;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: bc,
        ..Default::default()
    }))?;
    println!("Adapter: {}", adapter.get_info().name);
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let compositor = Compositor::new(&device, 4096);
    let pixel = [
        [40, 104, 208, 255],
        [222, 31, 72, 180],
        [18, 218, 56, 160],
        [255, 222, 46, 220],
    ];
    let images = pixel.map(rgba);
    let mask = rgba([128, 0, 0, 255]);
    let slot = MaterialSlot {
        part: Tgi {
            type_id: 0x034a_eecb,
            group: 0,
            instance: 3,
        },
        variant: Some(0),
        map: Map::Color,
    };
    let mut layers = [
        Layer {
            image: Some(&images[1]),
            mask: Some(&mask),
            opacity: 0.75,
        },
        Layer {
            image: Some(&images[2]),
            mask: None,
            opacity: 1.0,
        },
        Layer {
            image: Some(&images[3]),
            mask: None,
            opacity: 0.4,
        },
    ];
    let draw = |layers: &[Layer<'_>], slot| -> anyhow::Result<_> {
        compositor.compose(
            &device,
            &queue,
            &Recipe {
                slot,
                base: &images[0],
                layers,
            },
        )
    };
    let full = draw(&layers, slot)?;
    assert_eq!(full.slot(), slot);
    let reference = reference_color(pixel, [true; 3], [0, 1, 2], true);
    let composed = read_pixel(&device, &queue, full.texture())?;
    near(composed, reference);
    assert_eq!(compositor.resident_bytes(), 4);
    let swapped = draw(&[layers[2], layers[1], layers[0]], slot)?;
    let reordered = read_pixel(&device, &queue, swapped.texture())?;
    near(
        reordered,
        reference_color(pixel, [true; 3], [2, 1, 0], true),
    );
    assert_ne!(composed, reordered);
    drop(swapped);
    for i in 0..3 {
        let mut enabled = [true; 3];
        enabled[i] = false;
        let image = layers[i].image.take();
        let result = draw(&layers, slot)?;
        assert_eq!(result.skipped(), &[SkippedLayer { index: i }]);
        let observed = read_pixel(&device, &queue, result.texture())?;
        near(observed, reference_color(pixel, enabled, [0, 1, 2], true));
        assert_ne!(observed, composed);
        layers[i].image = image;
    }
    let linear = draw(
        &layers,
        MaterialSlot {
            map: Map::LinearData,
            ..slot
        },
    )?;
    let linear_pixel = read_pixel(&device, &queue, linear.texture())?;
    near(
        linear_pixel,
        reference_color(pixel, [true; 3], [0, 1, 2], false),
    );
    assert_ne!(linear_pixel, composed);
    assert!(compositor.downsample(&device, &queue, &linear).is_err());
    drop(linear);
    {
        let source = PreparedTexture {
            size: [2, 2],
            row_pitch: 8,
            layout: PixelLayout::Rgba8,
            data: vec![255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 0, 0, 0, 255, 0],
        };
        let map = compositor.compose(
            &device,
            &queue,
            &Recipe {
                slot,
                base: &source,
                layers: &[],
            },
        )?;
        let reduced = compositor.downsample(&device, &queue, &map)?;
        assert_eq!(reduced.slot(), slot);
        assert_eq!(
            [reduced.texture().width(), reduced.texture().height()],
            [1, 1]
        );
        near(
            read_pixel(&device, &queue, reduced.texture())?,
            [188, 188, 0, 128],
        );
        assert_eq!(compositor.resident_bytes(), 4 + 16 + 4);
    }
    // Fair hair with a dark strand, then with a hole, in every fourth texel.
    for (fourth, smaller) in [
        ([0, 0, 0, 255], [202, 184, 131, 255]),
        ([0; 4], [230, 210, 150, 191]),
    ] {
        let fair = [230, 210, 150, 255];
        let rows = [[fair, fourth], [fair, fair]].map(|pair| pair.concat().repeat(128));
        let hair = PreparedTexture {
            size: [256; 2],
            row_pitch: 1024,
            layout: PixelLayout::Rgba8,
            data: rows.concat().repeat(128),
        };
        let recipe = Recipe {
            slot,
            base: &hair,
            layers: &[],
        };
        let compositor = Compositor::new(&device, 1 << 22);
        let map = compositor.compose(&device, &queue, &recipe)?;
        let half = compositor.downsample(&device, &queue, &map)?;
        for (map, levels) in [(&map, 4), (&half, 3)] {
            assert_eq!(map.texture().mip_level_count(), levels, "down to 32 texels");
            let last = read_level(&device, &queue, map.texture(), levels - 1)?;
            near(last, smaller);
        }
        near(read_pixel(&device, &queue, map.texture())?, fair);
        near(read_pixel(&device, &queue, half.texture())?, smaller);
        device.poll(wgpu::PollType::wait_indefinitely())?;
        let bytes = [256, 128, 64, 32].map(|edge| 4 * edge * edge);
        let kept = bytes.iter().chain(&bytes[1..]).sum::<usize>();
        assert_eq!(compositor.resident_bytes(), kept);
    }
    let renderer = PreviewRenderer::new(&device, &queue);
    let (bindings, draws) = renderer.bind_character_colors(
        &device,
        &[std::sync::Arc::new(full)],
        &[
            MaterialSlot {
                variant: Some(1),
                ..slot
            },
            slot,
        ],
    )?;
    assert_eq!(draws, [None, Some(0)]);
    assert_eq!(compositor.resident_bytes(), 4);
    drop(bindings);
    assert_eq!(compositor.resident_bytes(), 0);
    assert!(Compositor::new(&device, 1)
        .compose(
            &device,
            &queue,
            &Recipe {
                slot,
                base: &images[0],
                layers: &[]
            }
        )
        .is_err());

    if !bc.is_empty() {
        let compressed = PreparedTexture {
            size: [4, 4],
            row_pitch: 8,
            layout: PixelLayout::Bc1,
            data: vec![0, 0xf8, 0, 0, 0, 0, 0, 0],
        };
        let result = compositor.compose(
            &device,
            &queue,
            &Recipe {
                slot,
                base: &compressed,
                layers: &[],
            },
        )?;
        assert_eq!(
            read_pixel(&device, &queue, result.texture())?,
            [255, 0, 0, 255]
        );
    }
    let translucent = rgba([32, 180, 64, 125]);
    let result = compositor.compose(
        &device,
        &queue,
        &Recipe {
            slot,
            base: &translucent,
            layers: &[],
        },
    )?;
    near(
        read_pixel(&device, &queue, result.texture())?,
        [32, 180, 64, 125],
    );
    device.poll(wgpu::PollType::wait_indefinitely())?;
    anyhow::ensure!(
        pollster::block_on(validation.pop()).is_none(),
        "wgpu validation error"
    );
    Ok(())
}

fn rgba(pixel: [u8; 4]) -> PreparedTexture {
    PreparedTexture {
        size: [1, 1],
        row_pitch: 4,
        layout: PixelLayout::Rgba8,
        data: pixel.to_vec(),
    }
}

fn reference_color(
    pixel: [[u8; 4]; 4],
    enabled: [bool; 3],
    order: [usize; 3],
    srgb: bool,
) -> [u8; 4] {
    let decode = |byte: u8| {
        let c = f64::from(byte) / 255.;
        if !srgb {
            c
        } else if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let opacity = [0.75 * 128. / 255., 1., 0.4];
    let mut out = std::array::from_fn::<_, 3, _>(|i| decode(pixel[0][i]));
    for layer in order.into_iter().filter(|&layer| enabled[layer]) {
        let source = pixel[layer + 1];
        let alpha = f64::from(source[3]) / 255. * opacity[layer];
        for (i, value) in out.iter_mut().enumerate() {
            *value = decode(source[i]) * alpha + *value * (1. - alpha);
        }
    }
    std::array::from_fn(|i| {
        if i == 3 {
            return 255;
        }
        let c = out[i];
        let encoded = if !srgb {
            c
        } else if c <= 0.0031308 {
            c * 12.92
        } else {
            1.055 * c.powf(1. / 2.4) - 0.055
        };
        (encoded * 255.).round() as u8
    })
}

fn near(a: [u8; 4], b: [u8; 4]) {
    assert!(
        a.into_iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 2),
        "GPU {a:?} versus reference {b:?}"
    );
}

fn read_pixel(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
) -> anyhow::Result<[u8; 4]> {
    read_level(device, queue, texture, 0)
}

fn read_level(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    mip_level: u32,
) -> anyhow::Result<[u8; 4]> {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Compositor test readback"),
        size: 256,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            mip_level,
            ..texture.as_image_copy()
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                bytes_per_row: Some(256),
                rows_per_image: None,
                offset: 0,
            },
        },
        wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([encoder.finish()]);
    let (send, receive) = std::sync::mpsc::channel();
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = send.send(result);
        });
    device.poll(wgpu::PollType::wait_indefinitely())?;
    receive.recv_timeout(std::time::Duration::from_secs(3))??;
    let view = buffer.slice(..).get_mapped_range()?;
    Ok(view[..4].try_into()?)
}
