//! The water of a pool over a floor that is red on one side and green on the other.
use anyhow::Result;
use oh_formats::rcol::Mesh;
use oh_render::preview::{
    prepare_mesh, wgpu, CameraView, CascadeSettings, GammaCurve, GpuMesh, PixelLayout,
    PoolMaterialSource, PreparedCube, PreparedTexture, PreviewRenderer, RenderTarget, SceneBatches,
    SceneEffects, SceneLight, SceneRenderer, SeaMaterialSource, SeaProfile, StaticBatch,
    WaterLight,
};

const SIDE: u32 = 64;

fn image(size: [u32; 2], data: Vec<u8>) -> PreparedTexture {
    PreparedTexture {
        size,
        row_pitch: size[0] * 4,
        layout: PixelLayout::Rgba8,
        data,
    }
}

fn texel(rgba: [u8; 4]) -> PreparedTexture {
    image([1; 2], rgba.to_vec())
}

fn cube(rgba: [u8; 4]) -> PreparedCube {
    PreparedCube {
        faces: std::array::from_fn(|_| vec![texel(rgba)]),
    }
}

/// Ripples without a slope, and ripples that lean to one side or the other.
fn ripples(steep: bool) -> [Vec<PreparedTexture>; 2] {
    let flat = [128, 128, 255, 255];
    let leaning = [[255, 128, 128, 255], [0, 128, 128, 255]].concat();
    [(); 2].map(|_| {
        if steep {
            vec![
                image([2; 2], [leaning.clone(), leaning.clone()].concat()),
                texel(flat),
            ]
        } else {
            vec![texel(flat)]
        }
    })
}

/// One black drop in each quarter of the map, the rest leaves the water alone.
fn drops() -> Vec<PreparedTexture> {
    let texels = (0..64).flat_map(|i| {
        let level = if i % 4 == 1 && i / 8 % 4 == 2 { 0 } else { 255 };
        [level, level, level, 255]
    });
    vec![image([8; 2], texels.collect())]
}

/// Which water lies in the view.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Pool,
    Pond,
    Sea,
}

struct Stage {
    device: wgpu::Device,
    queue: wgpu::Queue,
    preview: PreviewRenderer,
    renderer: SceneRenderer,
}

/// One view of the pool.
#[derive(Clone, Copy)]
struct Look {
    eye: [f32; 3],
    water: bool,
    kind: Kind,
    indoors: bool,
    steep: bool,
    seconds: f32,
    /// The height of a grey ceiling, if any.
    lid: Option<f32>,
    /// Where the light of the hour stands and how it glints, if known.
    light: Option<([f32; 3], [f32; 3])>,
}

const ABOVE: Look = Look {
    eye: [0., 5., 0.01],
    water: true,
    kind: Kind::Pool,
    indoors: false,
    steep: false,
    seconds: 0.,
    lid: None,
    light: None,
};

impl Stage {
    fn new() -> Result<Self> {
        let gpu = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(gpu.request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let preview = PreviewRenderer::new(&device, &queue);
        let settings = CascadeSettings {
            resolution: 64,
            ..Default::default()
        };
        let renderer = SceneRenderer::new(&device, &preview, settings)?;
        Ok(Self {
            device,
            queue,
            preview,
            renderer,
        })
    }

    fn level(
        &self,
        y: f32,
        [x0, x1]: [f32; 2],
        normal: [f32; 3],
        rgba: [u8; 4],
    ) -> Result<GpuMesh> {
        let corners = [[x0, 9.], [x1, 9.], [x1, -9.], [x0, -9.]];
        let mesh = prepare_mesh(&Mesh {
            positions: corners.map(|[x, z]| [x, y, z]).to_vec(),
            normals: vec![normal; 4],
            uvs: corners.to_vec(),
            indices: vec![0, 1, 2, 0, 2, 3],
            ..Default::default()
        })?;
        let images = (self.preview).upload_images(&self.device, &self.queue, &[texel(rgba)]);
        self.preview
            .upload(&self.device, &mesh, &images, &[Some(0)])
    }

    /// A pond or the sea below a sky that is lighter to one side.
    fn open_water(&self, sea: bool) -> Result<GpuMesh> {
        let mut water = self.level(0., [-9., 9.], [1., 0., 0.], [0; 4])?;
        let half = [[0, 0, 0, 255], [255; 4]].concat();
        let source = SeaMaterialSource {
            waves: &[texel([0, 0, 127, 0])],
            reflection: &PreparedCube {
                faces: std::array::from_fn(|_| {
                    vec![image([2; 2], half.repeat(2)), texel([128; 4])]
                }),
            },
            profile: SeaProfile {
                water_tint: [1.; 3],
                horizon: [[1.; 3]; 2],
                wave_offset: [0.; 2],
                lot_heading: 0.,
                transparency_range: 1.,
                transparency_min: 0.,
                lot_wave_scales: [0.1; 4],
                lot_wave_slopes: [0.1; 2],
            },
        };
        let (gpu, budget) = ((&self.device, &self.queue), 1 << 20);
        if sea {
            (self.preview).set_sea_surface(gpu, &mut water, &source, budget)?;
        } else {
            (self.preview).set_lot_water_surface(gpu, &mut water, &source, budget)?;
        }
        Ok(water)
    }

    fn rain(&self, frames: u32) -> Result<()> {
        for _ in 0..frames {
            let gpu = (&self.device, &self.queue);
            (self.preview).rain_on_water(gpu, (1., 1. / 60.), || Ok(drops()))?;
        }
        Ok(())
    }

    fn shot(&self, look: Look) -> Result<Vec<[u8; 4]>> {
        let (device, queue) = (&self.device, &self.queue);
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let up = [0., 1., 0.];
        let mut meshes = vec![
            self.level(-1., [-9., 0.], up, [255, 0, 0, 255])?,
            self.level(-1., [0., 9.], up, [0, 255, 0, 255])?,
        ];
        if look.water && look.kind != Kind::Pool {
            meshes.push(self.open_water(look.kind == Kind::Sea)?);
        } else if look.water {
            let room = [f32::from(u8::from(look.indoors)), 0., 0.];
            let mut water = self.level(0., [-9., 9.], room, [0; 4])?;
            let ripples = ripples(look.steep);
            let material = self.preview.upload_pool_material(
                device,
                queue,
                &PoolMaterialSource {
                    ripples: ripples.each_ref().map(Vec::as_slice),
                    sky: &cube([255; 4]),
                },
            )?;
            water.set_pool_water(&material);
            meshes.push(water);
        }
        if let Some(y) = look.lid {
            meshes.push(self.level(y, [-9., 9.], up, [128, 128, 128, 255])?);
        }
        let surfaces: Vec<_> = meshes
            .iter()
            .map(|mesh| StaticBatch { mesh, parts: None })
            .collect();
        // So large a coefficient leaves the values as they are.
        let mut view = CameraView::look_at(look.eye, [0.; 3], 1., [0.1, 50.])?
            .with_gamma_curve(GammaCurve::new([1e6; 3])?);
        if let Some((toward_light, glint)) = look.light {
            view = view.with_water_light(WaterLight {
                tint: [0.; 3],
                horizon: [[0.; 3]; 2],
                toward_sun: [0., 1., 0.],
                toward_light,
                glint,
            })?;
        }
        let target = RenderTarget::new(device, [SIDE; 2]);
        let sky = self
            .preview
            .upload_cube(device, queue, &cube([0, 0, 255, 255]))?;
        self.renderer.draw_with_effects(
            (device, queue),
            &self.preview,
            &target,
            (&view, 0., None, None),
            &SceneBatches {
                surfaces: &surfaces,
                objects: None,
            },
            (
                SceneLight {
                    shadows: false,
                    toward_light: [0., 1., 0.],
                    ..Default::default()
                },
                SceneEffects {
                    fallback: Some(&sky),
                    water_seconds: look.seconds,
                    ..Default::default()
                },
            ),
        )?;
        let pitch = 256;
        let pixels = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(pitch * SIDE),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            target.color.texture().as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &pixels,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(pitch),
                    rows_per_image: None,
                },
            },
            target.color.texture().size(),
        );
        encoder.map_buffer_on_submit(&pixels, wgpu::MapMode::Read, .., |result| result.unwrap());
        queue.submit([encoder.finish()]);
        device.poll(wgpu::PollType::wait_indefinitely())?;
        assert_eq!(
            pollster::block_on(scope.pop()).map(|error| error.to_string()),
            None
        );
        let bytes = pixels.slice(..).get_mapped_range()?;
        Ok(bytes.as_chunks::<4>().0.to_vec())
    }
}

fn differing(a: &[[u8; 4]], b: &[[u8; 4]]) -> usize {
    let far = |(a, b): (&[u8; 4], &[u8; 4])| (0..3).any(|i| a[i].abs_diff(b[i]) > 8);
    a.iter().zip(b).filter(|&pair| far(pair)).count()
}

fn blue(pixels: &[[u8; 4]]) -> u32 {
    pixels.iter().map(|rgba| u32::from(rgba[2])).sum::<u32>() / (SIDE * SIDE)
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn a_pool_shows_what_is_in_it_through_moving_ripples() -> Result<()> {
    let stage = Stage::new()?;
    let dry = stage.shot(Look {
        water: false,
        ..ABOVE
    })?;
    let middle = |pixels: &[[u8; 4]], x: u32| pixels[(SIDE / 2 * SIDE + x) as usize];
    let sides = [20, 44].map(|x| middle(&dry, x));
    assert!(sides[0][1] > 40 && sides[1][0] > 40, "{sides:?}");
    // Away from the glint of the sun, still water changes nothing.
    let still = stage.shot(ABOVE)?;
    for x in [8, 20, 44, 56] {
        let [a, b] = [&dry, &still].map(|shot| middle(shot, x));
        assert!((0..3).all(|i| a[i].abs_diff(b[i]) <= 8), "{a:?} {b:?}");
    }
    // The ripples bend what lies below them, and they move.
    let waving = Look {
        steep: true,
        ..ABOVE
    };
    let bent = stage.shot(waving)?;
    let red = |pixels: &[[u8; 4]]| pixels.iter().filter(|p| p[0] > p[1]).count();
    assert!(
        differing(&dry, &bent) > 20,
        "{} of {}",
        red(&bent),
        red(&dry)
    );
    let later = stage.shot(Look {
        seconds: 12.,
        ..waving
    })?;
    assert!(differing(&bent, &later) > 20);
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn a_pool_mirrors_the_sky_at_a_low_angle_below_what_covers_it() -> Result<()> {
    let stage = Stage::new()?;
    let low = Look {
        eye: [0., 1., 6.],
        ..ABOVE
    };
    let dry = stage.shot(Look {
        water: false,
        ..low
    })?;
    let wet = stage.shot(low)?;
    assert!(
        blue(&wet) > blue(&dry) + 40,
        "{} {}",
        blue(&wet),
        blue(&dry)
    );
    let covered = Look {
        lid: Some(0.5),
        ..low
    };
    let bare = Look {
        water: false,
        ..covered
    };
    assert_eq!(differing(&stage.shot(covered)?, &stage.shot(bare)?), 0);
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn rings_of_drops_lie_on_open_water_until_the_rain_is_over() -> Result<()> {
    let stage = Stage::new()?;
    let low = [0., 2., 6.];
    let views = [
        (Kind::Pool, false, ABOVE.eye),
        (Kind::Pool, true, ABOVE.eye),
        (Kind::Pond, false, low),
        (Kind::Sea, false, low),
    ]
    .map(|(kind, indoors, eye)| Look {
        kind,
        indoors,
        eye,
        ..ABOVE
    });
    let calm = views.map(|look| stage.shot(look));
    stage.rain(30)?;
    for (look, calm) in views.iter().zip(&calm) {
        let calm = calm.as_ref().unwrap();
        let first = stage.shot(*look)?;
        let changed = differing(calm, &first);
        // No drop falls into a pool inside a house.
        assert_eq!(changed > 20, !look.indoors, "{changed}");
    }
    let before = stage.shot(views[3])?;
    stage.rain(10)?;
    assert!(differing(&before, &stage.shot(views[3])?) > 20, "they move");
    stage.preview.dry_water((&stage.device, &stage.queue));
    for (look, calm) in views.iter().zip(&calm) {
        assert_eq!(&stage.shot(*look)?, calm.as_ref().unwrap());
    }
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn rain_takes_the_ripples_from_the_pools_outdoors() -> Result<()> {
    let stage = Stage::new()?;
    // How many points the ripples of the pool change.
    let rippled = |indoors| -> Result<usize> {
        let [flat, steep] = [false, true].map(|steep| {
            stage.shot(Look {
                indoors,
                steep,
                ..ABOVE
            })
        });
        Ok(differing(&flat?, &steep?))
    };
    let dry = [rippled(false)?, rippled(true)?];
    assert!(dry[0] > 20 && dry[1] > 20, "{dry:?}");
    stage.rain(30)?;
    let wet = [rippled(false)?, rippled(true)?];
    assert_eq!(wet, [0, dry[1]]);
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn a_pool_glints_in_the_light_of_the_hour() -> Result<()> {
    let stage = Stage::new()?;
    let middle = |light| -> Result<[u8; 4]> {
        let pixels = stage.shot(Look { light, ..ABOVE })?;
        Ok(pixels[(SIDE / 2 * SIDE + SIDE / 2) as usize])
    };
    let up = [0., 1., 0.];
    let sun = middle(None)?;
    assert!(sun[2] > 200, "{sun:?}");
    let evening = middle(Some((up, [0.; 3])))?;
    assert!(evening[2] < 60, "{evening:?}");
    let moon = middle(Some((up, [0., 0., 1.])))?;
    assert!(moon[2] > 200, "{moon:?}");
    let low = middle(Some(([1., 0.2, 0.], [1.; 3])))?;
    assert!(low[2] < 60, "{low:?}");
    Ok(())
}
