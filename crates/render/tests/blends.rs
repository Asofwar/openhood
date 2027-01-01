//! Parts that mix with the solid scene, on a wall behind a pane.
use anyhow::Result;
use oh_formats::rcol::{Blend, Mesh, MeshPart, Shine};
use oh_render::preview::{
    prepare_mesh, wgpu, CameraView, CascadeSettings, GammaCurve, GpuMesh, Instance, InstanceBatch,
    InstanceBuffer, PixelLayout, PreparedCube, PreparedTexture, PreviewRenderer, RenderTarget,
    SceneBatches, SceneInstances, SceneLight, SceneProbe, SceneRenderer, SceneSurface,
    SeaMaterialSource, SeaProfile, StaticBatch, TerrainFog, WaterLight,
};

const CORNERS: [[f32; 2]; 4] = [[-9., -9.], [9., -9.], [9., 9.], [-9., 9.]];

/// A wall at the origin and a pane one metre in front of it, whose normal is
/// `normal`. Both cover the whole picture.
fn room(normal: [f32; 3]) -> Mesh {
    let plane = |z| CORNERS.map(|[x, y]| [x, y, z]);
    let part = |indices| MeshPart {
        name: 0,
        flags: 0,
        indices,
        materials: Vec::new(),
        textures: Vec::new(),
    };
    Mesh {
        positions: [plane(0.), plane(1.)].concat(),
        normals: [[[0., 0., 1.]; 4], [normal; 4]].concat(),
        uvs: vec![[0.5; 2]; 8],
        indices: vec![0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7],
        parts: vec![part(0..6), part(6..12)],
        part_shaders: vec![None; 2],
        ..Default::default()
    }
}

fn texel(rgba: [u8; 4]) -> PreparedTexture {
    PreparedTexture {
        size: [1; 2],
        row_pitch: 4,
        layout: PixelLayout::Rgba8,
        data: rgba.to_vec(),
    }
}

struct Stage {
    device: wgpu::Device,
    queue: wgpu::Queue,
    preview: PreviewRenderer,
    renderer: SceneRenderer,
}

fn stage() -> Result<Stage> {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    if cfg!(windows) {
        descriptor.backends = wgpu::Backends::DX12;
    }
    let gpu = wgpu::Instance::new(descriptor);
    let adapter = pollster::block_on(gpu.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let preview = PreviewRenderer::new(&device, &queue);
    let settings = CascadeSettings {
        resolution: 64,
        ..Default::default()
    };
    let renderer = SceneRenderer::new(&device, &preview, settings)?;
    Ok(Stage {
        device,
        queue,
        preview,
        renderer,
    })
}

/// The middle of the picture with the pane mixed in, with a map if given.
fn picture(blend: Blend, normal: [f32; 3], map: Option<[u8; 4]>) -> Result<[f32; 3]> {
    faded(blend, normal, map, 1.)
}

/// The same while the wall and its pane have only `opacity`.
fn faded(blend: Blend, normal: [f32; 3], map: Option<[u8; 4]>, opacity: f32) -> Result<[f32; 3]> {
    let stage = stage()?;
    let (device, queue, preview) = (&stage.device, &stage.queue, &stage.preview);
    let maps = [texel([188, 188, 188, 255]), texel(map.unwrap_or_default())];
    let images = preview.upload_images(device, queue, &maps);
    let used = [Some(0), map.map(|_| 1)];
    let mesh = prepare_mesh(&room(normal))?;
    let mut mesh = preview.upload(device, &mesh, &images, &used)?;
    preview.set_mesh_blends(device, &mut mesh, &[(1, blend)])?;
    let buffer = InstanceBuffer::new(device, 1)?;
    let objects = SceneInstances {
        buffer: &buffer,
        transforms: &[Instance::new([0.; 3], 1., 0.)],
        batches: &[InstanceBatch {
            mesh: &mesh,
            instances: 0..1,
            opacity,
        }],
        individual_draws: false,
    };
    let scene = SceneBatches {
        surfaces: &[],
        objects: Some(objects),
    };
    stage.shot(&scene, [0., 0., 5.], [0.; 3], None)
}

impl Stage {
    /// Turns `mesh` into the sea or a pond under a sky of one colour.
    fn set_water(&self, mesh: &mut GpuMesh, sea: bool) -> Result<()> {
        let gpu = (&self.device, &self.queue);
        let waves = [texel([0, 0, 127, 0])];
        let reflection = PreparedCube {
            faces: std::array::from_fn(|_| vec![texel([0, 0, 255, 255])]),
        };
        let source = SeaMaterialSource {
            waves: &waves,
            reflection: &reflection,
            profile: SeaProfile {
                water_tint: [0.; 3],
                horizon: [[0.4; 3]; 2],
                wave_offset: [0.; 2],
                lot_heading: 0.,
                transparency_range: 1.,
                transparency_min: 0.,
                lot_wave_scales: [0.1; 4],
                lot_wave_slopes: [0.1; 2],
            },
        };
        if sea {
            self.preview.set_sea_surface(gpu, mesh, &source, 1 << 20)
        } else {
            self.preview
                .set_lot_water_surface(gpu, mesh, &source, 1 << 20)
        }
    }

    /// The colour in the middle of the picture.
    fn shot(
        &self,
        scene: &SceneBatches<'_>,
        eye: [f32; 3],
        target: [f32; 3],
        water: Option<WaterLight>,
    ) -> Result<[f32; 3]> {
        // So large a coefficient leaves the values as they are.
        let mut view = CameraView::look_at(eye, target, 1., [0.1, 50.])?
            .with_gamma_curve(GammaCurve::new([1e6; 3])?);
        if let Some(water) = water {
            view = view.with_water_light(water)?;
        }
        self.pixel(scene, &view)
    }

    fn pixel(&self, scene: &SceneBatches<'_>, view: &CameraView) -> Result<[f32; 3]> {
        self.lit_pixel(scene, view, None, SceneLight::default().toward_light)
    }

    fn lit_pixel(
        &self,
        scene: &SceneBatches<'_>,
        view: &CameraView,
        probe: Option<&SceneProbe>,
        toward_light: [f32; 3],
    ) -> Result<[f32; 3]> {
        let (device, queue) = (&self.device, &self.queue);
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let target = RenderTarget::new(device, [1; 2]);
        let light = SceneLight {
            toward_light,
            shadows: false,
            ..Default::default()
        };
        let gpu = (device, queue);
        self.renderer.draw_with_probe(
            gpu,
            &self.preview,
            &target,
            (view, 0., probe),
            scene,
            light,
        )?;
        let pixel = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 4,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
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
        let error = pollster::block_on(scope.pop());
        assert!(error.is_none(), "{error:?}");
        Ok([rgba[0], rgba[1], rgba[2]].map(|channel| f32::from(channel) / 255.))
    }
}

fn near(got: [f32; 3], expected: [f32; 3]) {
    let close = got
        .iter()
        .zip(expected)
        .all(|(a, b)| (a - b).abs() <= 0.012);
    assert!(close, "{got:?} instead of {expected:?}");
}

const TOWARD_EYE: [f32; 3] = [0., 0., 1.];

#[test]
#[ignore = "requires a local wgpu adapter"]
fn glass_lets_the_scene_through_by_its_alpha() -> Result<()> {
    let glass = |diffuse, map| picture(Blend::Glass { diffuse }, TOWARD_EYE, map);
    let wall = glass([0.; 4], None)?;
    assert!(wall[0] > 0.1, "the wall is lit: {wall:?}");
    let through =
        |share: f32, color: [f32; 3]| [0, 1, 2].map(|i| wall[i] * (1. - share) + color[i] * share);
    // Unlit: the colour is the authored one.
    near(glass([0., 0., 0., 0.3], None)?, through(0.3, [0.; 3]));
    let blue = [0.1, 0.2, 0.8];
    near(glass([0.1, 0.2, 0.8, 0.5], None)?, through(0.5, blue));
    // A map multiplies the colour and the alpha.
    let half = glass([0.1, 0.2, 0.8, 1.], Some([255, 0, 255, 128]))?;
    near(half, through(128. / 255., [0.1, 0., 0.8]));
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn a_glow_adds_its_colour_and_never_darkens() -> Result<()> {
    let glow = |color: f32, contour, fade, normal| {
        let diffuse = [color, color, color, 1.];
        let blend = Blend::Glow {
            diffuse,
            contour,
            fade,
        };
        picture(blend, normal, Some([255, 0, 0, 255]))
    };
    // The black cone of a lamp that is off.
    let wall = glow(0., 1., 500., TOWARD_EYE)?;
    assert!(wall[0] > 0.1, "the wall is lit: {wall:?}");
    let more = |red: f32| [wall[0] + red, wall[1], wall[2]];
    near(glow(0.25, 1., 500., TOWARD_EYE)?, more(0.25));
    // The pane is four metres from the camera.
    near(glow(0.25, 1., 2., TOWARD_EYE)?, more(0.125));
    let aside = [0.8, 0., 0.6];
    near(glow(0.25, 2., 500., aside)?, more(0.25 * 0.36));
    near(glow(0.25, 1., 500., [0., 0., -1.])?, wall);
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn what_mixes_with_the_scene_fades_with_its_object() -> Result<()> {
    let shown = |blend, map, opacity| faded(blend, TOWARD_EYE, map, opacity);
    let glass = |diffuse| Blend::Glass { diffuse };
    for opacity in [0.75, 0.25] {
        // The wall fades too, so the scene behind the pane is that of clear glass.
        let behind = shown(glass([0.; 4]), None, opacity)?;
        let through = |share: f32, color: [f32; 3]| {
            [0, 1, 2].map(|i| behind[i] * (1. - share) + color[i] * share)
        };
        let blue = [0.1, 0.2, 0.8];
        let pane = shown(glass([0.1, 0.2, 0.8, 0.5]), None, opacity)?;
        near(pane, through(0.5 * opacity, blue));
        let glow = Blend::Glow {
            diffuse: [0.4, 0., 0., 1.],
            contour: 1.,
            fade: 500.,
        };
        let [red, green, blue] = behind;
        near(
            shown(glow, None, opacity)?,
            [red + 0.4 * opacity, green, blue],
        );
        // A lit part: its own colour is what it shows at full alpha.
        let own = picture(Blend::Alpha, TOWARD_EYE, Some([90, 200, 40, 255]))?;
        let half = shown(Blend::Alpha, Some([90, 200, 40, 128]), opacity)?;
        near(half, through(128. / 255. * opacity, own));
    }
    Ok(())
}

/// The ground of a pond seen from `eye`, `depth` below the water if there is any.
fn pond(depth: Option<f32>, eye: [f32; 3]) -> Result<[f32; 3]> {
    water(depth, eye, false, None)
}

/// The same for a pond or the sea in the light of an hour.
fn water(
    depth: Option<f32>,
    eye: [f32; 3],
    sea: bool,
    light: Option<WaterLight>,
) -> Result<[f32; 3]> {
    let stage = stage()?;
    let (device, queue, preview) = (&stage.device, &stage.queue, &stage.preview);
    let level = |y: f32, normal| Mesh {
        positions: CORNERS.map(|[x, z]| [x, y, -z]).to_vec(),
        normals: vec![normal; 4],
        uvs: CORNERS.to_vec(),
        indices: vec![0, 1, 2, 0, 2, 3],
        ..Default::default()
    };
    let ground = prepare_mesh(&level(0., [0., 1., 0.]))?;
    let images = preview.upload_images(device, queue, &[texel([188, 188, 188, 255])]);
    let ground = preview.upload(device, &ground, &images, &[Some(0)])?;
    let mut surfaces = vec![StaticBatch {
        mesh: &ground,
        parts: None,
    }];
    let shown;
    if let Some(depth) = depth {
        let mesh = prepare_mesh(&level(0.1, [depth, 0., 0.]))?;
        let mut mesh = preview.upload(device, &mesh, &images, &[None])?;
        stage.set_water(&mut mesh, sea)?;
        shown = mesh;
        surfaces.push(StaticBatch {
            mesh: &shown,
            parts: None,
        });
    }
    let scene = SceneBatches {
        surfaces: &surfaces,
        objects: None,
    };
    stage.shot(&scene, eye, [0., 0.1, 0.], light)
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn a_pond_shows_its_bed_from_above_and_the_sky_at_a_low_angle() -> Result<()> {
    let above = [0., 5., 0.01];
    let low = [0., 1.1, 6.];
    let bed = pond(None, above)?;
    near(pond(Some(1.), above)?, bed);
    let dry = pond(None, low)?;
    let wet = pond(Some(1.), low)?;
    assert!(
        wet[2] > dry[2] + 0.1 && wet[0] < dry[0] * 0.5,
        "{wet:?} over {dry:?}"
    );
    // At the very shore the water has no depth and cannot be seen.
    near(pond(Some(0.), low)?, dry);
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn a_pond_and_the_sea_take_the_light_of_the_hour() -> Result<()> {
    let low = [0., 1.1, 6.];
    let hour = |horizon, toward_sun| WaterLight {
        tint: horizon,
        horizon: [horizon; 2],
        toward_sun,
        toward_light: [0., 1., 0.],
        glint: [1.; 3],
    };
    for sea in [false, true] {
        let shot = |light| water(Some(1.), low, sea, light);
        let noon = shot(Some(hour([0.4; 3], [0., 1., 0.])))?;
        let night = shot(Some(hour([0.02; 3], [0., -1., 0.])))?;
        assert!(night[2] < noon[2] * 0.5, "{night:?} {noon:?}");
        // The eye looks along -Z and sees the light side of the horizon there.
        let sided = |toward_sun| {
            shot(Some(WaterLight {
                horizon: [[0.; 3], [0.6; 3]],
                ..hour([0.; 3], toward_sun)
            }))
        };
        let [facing, turned] = [sided([0., 0., -1.])?, sided([0., 0., 1.])?];
        assert!(facing[2] > turned[2] + 0.1, "{facing:?} {turned:?}");
    }
    Ok(())
}

/// The sea has small tiles near a shore and large ones outside the terrain. Both
/// must look the same from every place, or a straight line shows where they meet.
#[test]
#[ignore = "requires a local wgpu adapter"]
fn the_sea_looks_the_same_in_small_and_in_large_tiles() -> Result<()> {
    let stage = stage()?;
    let images = stage
        .preview
        .upload_images(&stage.device, &stage.queue, &[]);
    let sea = |tiles: u16| -> Result<GpuMesh> {
        const SIDE: f32 = 80.;
        let mut mesh = Mesh::default();
        for z in 0..=tiles {
            for x in 0..=tiles {
                let [x, z] = [x, z].map(|at| SIDE * (f32::from(at) / f32::from(tiles) - 0.5));
                mesh.positions.push([x, 0., z]);
                mesh.normals.push([1., 0., 0.]);
                mesh.uvs.push([x, z]);
            }
        }
        let row = u32::from(tiles) + 1;
        for z in 0..row - 1 {
            for x in 0..row - 1 {
                let at = z * row + x;
                (mesh.indices).extend([at, at + row, at + row + 1, at, at + row + 1, at + 1]);
            }
        }
        let mesh = prepare_mesh(&mesh)?;
        let mut mesh = (stage.preview).upload(&stage.device, &mesh, &images, &[None])?;
        stage.set_water(&mut mesh, true)?;
        Ok(mesh)
    };
    let [small, large] = [sea(160)?, sea(2)?];
    let see = |mesh, eye, target, fog: [f32; 3]| {
        let view = CameraView::look_at(eye, target, 1., [0.1, 100.])?
            .with_gamma_curve(GammaCurve::new([1e6; 3])?)
            .with_terrain_fog(TerrainFog::new(fog, [1., 0., 0.])?);
        let surfaces = [StaticBatch { mesh, parts: None }];
        let scene = SceneBatches {
            surfaces: &surfaces,
            objects: None,
        };
        stage.pixel(&scene, &view)
    };
    // Low over the water with a short fog, high above it and straight down.
    let short = [0.5, 12., 3.];
    for (eye, target, fog) in [
        ([1., 1., 1.], [4., 0., 3.], short),
        ([1., 1., 1.], [9., 0., 6.], short),
        ([1., 1., 1.], [14., 0., 9.], short),
        ([1., 1., 1.], [30., 0., 20.], short),
        ([5., 25., 5.], [30., 0., 20.], [1., 50., 3.]),
        ([5., 25., 5.], [5., 0., 5.01], [1., 50., 3.]),
    ] {
        let [fine, coarse] = [&small, &large].map(|mesh| see(mesh, eye, target, fog));
        near(coarse?, fine?);
    }
    // Behind the end of the fog nothing of the water is left.
    near(see(&large, [1.; 3], [14., 0., 9.], short)?, [1., 0., 0.]);
    Ok(())
}

#[test]
#[ignore = "requires a GPU adapter without a window"]
fn a_material_has_its_own_factor_and_holes() -> Result<()> {
    let stage = stage()?;
    let (device, queue, preview) = (&stage.device, &stage.queue, &stage.preview);
    let wall = preview.upload_image(device, queue, &texel([0, 188, 0, 255]));
    let pane = preview.upload_image(device, queue, &texel([188, 188, 188, 51]));
    let shot = |style| {
        let slots = [(&wall, None, SceneSurface::Object), (&pane, None, style)];
        let images = preview.bind_scene_images(device, slots);
        let mesh = prepare_mesh(&room([0., 0., 1.]))?;
        let mesh = preview.upload(device, &mesh, &images, &[Some(0), Some(1)])?;
        let objects = SceneInstances {
            buffer: &InstanceBuffer::new(device, 1)?,
            transforms: &[Instance::new([0.; 3], 1., 0.)],
            batches: &[InstanceBatch {
                mesh: &mesh,
                instances: 0..1,
                opacity: 1.,
            }],
            individual_draws: false,
        };
        let scene = SceneBatches {
            surfaces: &[],
            objects: Some(objects),
        };
        stage.shot(&scene, [0., 0., 5.], [0.; 3], None)
    };
    let material = |color, cutoff| {
        shot(SceneSurface::Material {
            color,
            cutoff,
            shine: None,
        })
    };
    let behind = shot(SceneSurface::Object)?;
    assert_eq!((behind[0], behind[2]), (0., 0.));
    // The map alone would leave a hole. The material decides.
    let white = material([1.; 3], 0.)?;
    assert!(white[0] > 0.05, "{white:?}");
    assert_eq!(material([1.; 3], 51. / 255.)?, white);
    assert_eq!(material([1.; 3], 52. / 255.)?, behind);
    let wilted = material([0.5, 0.25, 0.], 0.)?;
    for (value, expected) in wilted.iter().zip([0.5, 0.25, 0.]) {
        assert!((value - white[0] * expected).abs() < 0.01, "{wilted:?}");
    }
    Ok(())
}

/// A probe of an empty scene, and the gray that such a scene is cleared to.
fn gray_surroundings(stage: &Stage) -> Result<(SceneProbe, f32)> {
    let gpu = (&stage.device, &stage.queue);
    let (device, preview) = (gpu.0, &stage.preview);
    let around = 32. / 255.;
    let mut probe = SceneProbe::new(device, preview, 16)?;
    let black = PreparedCube {
        faces: std::array::from_fn(|_| vec![texel([0, 0, 0, 255])]),
    };
    probe.configure_exterior_diffuse([[0.; 3]; 2], black)?;
    probe.prepare_diffuse_fallback(gpu)?;
    probe.set_raw_capture_color(true);
    let empty = SceneBatches {
        surfaces: &[],
        objects: None,
    };
    let origin = CameraView::look_at([0., 0., 3.], [0.; 3], 1., [0.1, 100.])?;
    let light = SceneLight::default();
    stage
        .renderer
        .capture_probe(gpu, preview, &mut probe, (&origin, 0.), &empty, light)?;
    device.poll(wgpu::PollType::wait_indefinitely())?;
    assert!(probe.poll(gpu, preview, || 1.)?);
    Ok((probe, around))
}

#[test]
#[ignore = "requires a GPU adapter without a window"]
fn a_pane_of_a_building_adds_the_sky_and_the_sun_at_a_low_angle() -> Result<()> {
    let stage = stage()?;
    let (device, queue, preview) = (&stage.device, &stage.queue, &stage.preview);
    let (probe, around) = gray_surroundings(&stage)?;
    let images = preview.upload_images(device, queue, &[texel([188, 188, 188, 255])]);
    let clear = Blend::Glass { diffuse: [0.; 4] };
    let shot = |blend, normal, [eye, target]: [[f32; 3]; 2], toward_light, opacity| {
        let mesh = prepare_mesh(&room(normal))?;
        let mut mesh = preview.upload(device, &mesh, &images, &[Some(0), None])?;
        preview.set_mesh_blends(device, &mut mesh, &[(1, blend)])?;
        let scene = SceneBatches {
            surfaces: &[],
            objects: Some(SceneInstances {
                buffer: &InstanceBuffer::new(device, 1)?,
                transforms: &[Instance::new([0.; 3], 1., 0.)],
                batches: &[InstanceBatch {
                    mesh: &mesh,
                    instances: 0..1,
                    opacity,
                }],
                individual_draws: false,
            }),
        };
        let view = CameraView::look_at(eye, target, 1., [0.1, 50.])?
            .with_sun_color([0.5, 0.25, 0.])
            .with_gamma_curve(GammaCurve::new([1e6; 3])?);
        stage.lit_pixel(&scene, &view, Some(&probe), toward_light)
    };
    let front = [[0., 0., 5.], [0.; 3]];
    let (above, ahead) = ([0., 1., 0.], [0., 0., 1.]);
    // It is clear from the front, even where the sun would be reflected.
    let wall = shot(clear, TOWARD_EYE, front, ahead, 1.)?;
    assert!(wall[0] > 0.1, "the wall is lit: {wall:?}");
    near(shot(Blend::Pane, TOWARD_EYE, front, ahead, 1.)?, wall);
    let added = |normal, toward_light, opacity| {
        let without = shot(clear, normal, front, toward_light, opacity)?;
        let with = shot(Blend::Pane, normal, front, toward_light, opacity)?;
        anyhow::Ok([0, 1, 2].map(|i| with[i] - without[i]))
    };
    let edge = added([1., 0., 0.], above, 1.)?;
    near(edge, [edge[0]; 3]);
    assert!((0.7..1.01).contains(&(edge[0] / around)), "{edge:?}");
    // 1.5 * (1 - 0.28)^3
    let (low, share) = ([0.96, 0., 0.28], 0.56);
    let sky = added(low, above, 1.)?;
    near(sky, [edge[0] * share; 3]);
    // The sun stands where the eye sees its reflection.
    let reflected = [0.5376, 0., -0.8432];
    let sunny = added(low, reflected, 1.)?;
    near(sunny, [sky[0] + 0.5 * share, sky[1] + 0.25 * share, sky[2]]);
    near(
        added(low, reflected, 0.5)?,
        sunny.map(|channel| channel * 0.5),
    );
    // The side that looks into the building is not drawn.
    let inside = [[0., 0., 0.5], [0., 0., 5.]];
    let out = shot(clear, TOWARD_EYE, inside, above, 1.)?;
    near(shot(Blend::Pane, TOWARD_EYE, inside, above, 1.)?, out);
    Ok(())
}

#[test]
#[ignore = "requires a GPU adapter without a window"]
fn black_paint_reflects_the_sun_and_the_surroundings() -> Result<()> {
    let stage = stage()?;
    let gpu = (&stage.device, &stage.queue);
    let (device, queue) = gpu;
    let preview = &stage.preview;
    let (probe, around) = gray_surroundings(&stage)?;
    let paint = preview.upload_image(device, queue, &texel([0, 0, 0, 255]));
    let full = preview.upload_image(device, queue, &texel([255; 4]));
    let none = preview.upload_image(device, queue, &texel([0, 0, 0, 255]));
    let polished = |map: Option<&_>, power, eye, toward_light| {
        let shine = Shine {
            map: "00000000:00000000:0000000000000000".parse()?,
            color: [1., 0.5, 1.],
            power,
            offset: 0.5,
            level: 1.,
        };
        let style = SceneSurface::Material {
            color: [1.; 3],
            cutoff: 0.,
            shine: map.map(|map| (map, shine)),
        };
        let slots = [(&paint, None, style)];
        let images = preview.bind_scene_images(device, slots);
        let mesh = prepare_mesh(&room([0., 0., 1.]))?;
        let mesh = preview.upload(device, &mesh, &images, &[Some(0), Some(0)])?;
        let scene = SceneBatches {
            surfaces: &[],
            objects: Some(SceneInstances {
                buffer: &InstanceBuffer::new(device, 1)?,
                transforms: &[Instance::new([0.; 3], 1., 0.)],
                batches: &[InstanceBatch {
                    mesh: &mesh,
                    instances: 0..1,
                    opacity: 1.,
                }],
                individual_draws: false,
            }),
        };
        let view = CameraView::look_at(eye, [0., 0., 1.], 1., [0.1, 50.])?
            .with_gamma_curve(GammaCurve::new([1e6; 3])?);
        stage.lit_pixel(&scene, &view, Some(&probe), toward_light)
    };
    let shot = |map, eye, toward_light| polished(map, 200., eye, toward_light);
    let (front, aside) = ([0., 0., 5.], [3., 0., 1.5]);
    let (behind, ahead) = ([0., 0., -1.], [0., 0., 1.]);
    // Without a map for it the paint stays black, and a black map hides all.
    near(shot(None, front, ahead)?, [0.; 3]);
    near(shot(Some(&none), front, ahead)?, [0.; 3]);
    let colour = |share: f32| [share, share * 0.5, share];
    // One pixel sees much of the cube, and its smallest levels are darker at the corners.
    let middle = shot(Some(&full), front, behind)?;
    near(middle, colour(middle[0]));
    assert!((0.35..0.51).contains(&(middle[0] / around)), "{middle:?}");
    // At a low angle the surroundings show in full.
    let edge = shot(Some(&full), aside, behind)?;
    near(edge, colour(edge[0]));
    assert!((0.7..1.01).contains(&(edge[0] / around)), "{edge:?}");
    // The sun stands where the eye sees its reflection, and then elsewhere.
    near(shot(Some(&full), front, ahead)?, [1., 0.5 + middle[1], 1.]);
    near(shot(Some(&full), front, [0.6, 0., 0.8])?, middle);
    // Without a power the whole lit side shines, also away from the reflection.
    let low = [0.96, 0., 0.28];
    near(shot(Some(&full), aside, low)?, edge);
    near(
        polished(Some(&full), 0., aside, low)?,
        [1., 0.5 + edge[1], 1.],
    );
    Ok(())
}

#[test]
#[ignore = "requires a GPU adapter without a window"]
fn paint_in_a_room_reflects_the_cube_of_rooms_only() -> Result<()> {
    let stage = stage()?;
    let gpu = (&stage.device, &stage.queue);
    let (device, queue) = gpu;
    let preview = &stage.preview;
    // The surroundings outdoors differ from the cube of the rooms.
    let (mut outdoors, _) = gray_surroundings(&stage)?;
    let mut early = SceneProbe::new(device, preview, 16)?;
    let gray = PreparedCube {
        faces: std::array::from_fn(|_| vec![texel([102, 102, 102, 255])]),
    };
    let around = 102. / 255.;
    let cube = preview.upload_cube(device, queue, &gray)?;
    let black = preview.upload_image(device, queue, &texel([0, 0, 0, 255]));
    let full = preview.upload_image(device, queue, &texel([255; 4]));
    let shot = |map: Option<&_>, probe: &SceneProbe, eye, light| {
        let shine = Shine {
            map: "00000000:00000000:0000000000000000".parse()?,
            color: [1., 0.5, 1.],
            power: 200.,
            offset: 0.5,
            level: 0.,
        };
        let style = SceneSurface::Material {
            color: [1.; 3],
            cutoff: 0.,
            shine: map.map(|map| (map, shine)),
        };
        let images = preview.bind_scene_images(device, [(&black, None, style)]);
        let mesh = prepare_mesh(&room([0., 0., 1.]))?;
        let mesh = preview.upload(device, &mesh, &images, &[Some(0), Some(0)])?;
        let scene = SceneBatches {
            surfaces: &[],
            objects: Some(SceneInstances {
                buffer: &InstanceBuffer::new(device, 1)?,
                transforms: &[Instance::new([0.; 3], 1., 0.).with_interior_light(light)],
                batches: &[InstanceBatch {
                    mesh: &mesh,
                    instances: 0..1,
                    opacity: 1.,
                }],
                individual_draws: false,
            }),
        };
        let view = CameraView::look_at(eye, [0., 0., 1.], 1., [0.1, 50.])?
            .with_gamma_curve(GammaCurve::new([1e6; 3])?);
        // The eye would see the reflection of this sun.
        stage.lit_pixel(&scene, &view, Some(probe), [0., 0., 1.])
    };
    let (front, aside) = ([0., 0., 5.], [3., 0., 1.5]);
    near(shot(Some(&full), &outdoors, front, [0.; 3])?, [0.; 3]);
    outdoors.set_room_cube(Some(cube.clone()));
    early.set_room_cube(Some(cube));
    let colour = |share: f32| [share * around, share * around * 0.5, share * around];
    // The cube is there before the first capture, and the light of the room adds nothing.
    for probe in [&outdoors, &early] {
        for light in [[0.; 3], [0.5; 3]] {
            near(shot(None, probe, front, light)?, [0.; 3]);
            near(shot(Some(&black), probe, front, light)?, [0.; 3]);
            near(shot(Some(&full), probe, front, light)?, colour(0.5));
            let edge = shot(Some(&full), probe, aside, light)?;
            near(edge, colour(edge[0] / around));
            assert!((0.7..1.01).contains(&(edge[0] / around)), "{edge:?}");
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn the_inner_side_of_a_distant_wall_does_not_show_through_it() -> Result<()> {
    let stage = stage()?;
    let (device, queue, preview) = (&stage.device, &stage.queue, &stage.preview);
    let [outer, inner] = [[200, 40, 40, 255], [40, 40, 200, 255]]
        .map(|color| preview.upload_baked_lot_image(device, queue, &texel(color)));
    // Two sides in one plane, the one that looks away drawn last.
    let mut walls = room([0., 0., -1.]);
    for position in &mut walls.positions {
        position[2] = 0.;
    }
    walls.indices[6..].reverse();
    let walls = prepare_mesh(&walls)?;
    let images = preview.bind_images([&outer, &inner]);
    let mut walls = preview.upload(device, &walls, &images, &[Some(0), Some(1)])?;
    walls.mark_as_baked_lot();
    let scene = SceneBatches {
        surfaces: &[StaticBatch {
            mesh: &walls,
            parts: None,
        }],
        objects: None,
    };
    let [red, _, blue] = stage.shot(&scene, [0., 0., 5.], [0.; 3], None)?;
    assert!(red > 2. * blue, "outside: {red} {blue}");
    let [red, _, blue] = stage.shot(&scene, [0., 0., -5.], [0.; 3], None)?;
    assert!(blue > 2. * red, "inside: {red} {blue}");
    Ok(())
}
