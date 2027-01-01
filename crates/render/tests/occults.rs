//! What the skin and eyes of occult Sims look like in the lit scene.
use anyhow::Result;
use glam::{Mat4, Vec3};
use oh_dbpf::Tgi;
use oh_formats::rcol::{Mesh, MeshPart};
use oh_render::{
    character_material::{Compositor, Layer, Map, MaterialSlot, Recipe},
    preview::{
        prepare_mesh, wgpu, CameraView, CascadeSettings, GammaCurve, GpuMaterials, GpuMesh,
        Influence, OccultSurface, PixelLayout, PortraitProgram, PortraitSurface, PreparedMesh,
        PreparedTexture, PreviewRenderer, RenderTarget, SceneBatches, SceneLight, SceneRenderer,
        Skinning, SkinningPipeline, StaticBatch,
    },
};

const SKIN: [u8; 4] = [140, 110, 90, 255];
const CLOTH: [u8; 4] = [60, 90, 120, 255];
const CLEAR: [u8; 4] = [0; 4];
/// Where the iris is on the picture of an eye, and a place beside it.
const IRIS: [f32; 2] = [0.086, 0.91];
const WHITE_OF_EYE: [f32; 2] = [0.15, 0.91];

struct Fixture {
    device: wgpu::Device,
    queue: wgpu::Queue,
    preview: PreviewRenderer,
    renderer: SceneRenderer,
    compositor: Compositor,
}

impl Fixture {
    fn new() -> Result<Self> {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        #[cfg(windows)]
        {
            descriptor.backends = wgpu::Backends::DX12;
        }
        let gpu = wgpu::Instance::new(descriptor);
        let adapter = pollster::block_on(gpu.request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let preview = PreviewRenderer::new(&device, &queue);
        let renderer = SceneRenderer::new(&device, &preview, CascadeSettings::default())?;
        let compositor = Compositor::new(&device, 1 << 20);
        Ok(Self {
            device,
            queue,
            preview,
            renderer,
            compositor,
        })
    }

    /// A square before the camera, all of which shows one point of its map.
    fn actor(&self, uv: [f32; 2], base: [u8; 4], over: [u8; 4], skin: bool) -> Result<GpuMesh> {
        let (mesh, materials, images) = self.parts(uv, [0., 0., 1.], &paint(base), over, skin)?;
        let mut mesh = self
            .preview
            .upload(&self.device, &mesh, &materials, &images)?;
        mesh.set_sim(&[], &[]);
        Ok(mesh)
    }

    fn parts(
        &self,
        uv: [f32; 2],
        normal: [f32; 3],
        base: &PreparedTexture,
        over: [u8; 4],
        skin: bool,
    ) -> Result<(PreparedMesh, GpuMaterials, Vec<Option<usize>>)> {
        let mesh = Mesh {
            positions: vec![[-1., -1., 0.], [1., -1., 0.], [1., 1., 0.], [-1., 1., 0.]],
            normals: vec![normal; 4],
            uvs: vec![uv; 4],
            indices: vec![0, 1, 2, 0, 2, 3],
            parts: vec![MeshPart {
                name: 0,
                flags: 0,
                indices: 0..6,
                materials: Vec::new(),
                textures: Vec::new(),
            }],
            part_shaders: vec![None],
            ..Default::default()
        };
        let slot = MaterialSlot {
            part: Tgi {
                type_id: 0,
                group: 0,
                instance: 1,
            },
            variant: None,
            map: Map::Color,
        };
        let recipe = Recipe {
            slot,
            base,
            layers: &[Layer {
                image: Some(&paint(over)),
                mask: None,
                opacity: 1.,
            }],
        };
        let gpu = (&self.device, &self.queue);
        let map = if skin {
            self.compositor.compose_skin(gpu.0, gpu.1, &recipe)?
        } else {
            self.compositor.compose(gpu.0, gpu.1, &recipe)?
        };
        assert_eq!(map.garment().is_some(), skin);
        let (materials, images) =
            self.preview
                .bind_character_colors(&self.device, &[map.into()], &[slot])?;
        Ok((prepare_mesh(&mesh)?, materials, images))
    }

    /// What a program of a portrait writes for the middle of a part.
    fn portrait(
        &self,
        mesh: &mut GpuMesh,
        pose: Option<&Skinning>,
        surface: PortraitSurface,
        words: &[u32],
    ) -> Result<[u8; 4]> {
        let target = RenderTarget::new(&self.device, [1; 2]);
        let view = front()?;
        let mut data = b"PSHD".to_vec();
        data.extend((words.len() as u32 * 4 + 8).to_le_bytes());
        for word in [&[0xffff_0200], words, &[0xffff]].concat() {
            data.extend(word.to_le_bytes());
        }
        let mut program = PortraitProgram::parse(&data, surface).expect("a short program");
        let [x, y, z] = view.eye();
        program.eye = [x, y, z, 1.];
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        self.preview
            .set_portrait_effect(&self.device, mesh, 0, &program, None)?;
        let models = [(&*mesh, pose)];
        self.preview
            .draw_group_portrait(&self.device, &self.queue, &target, &models, &view)?;
        let error = pollster::block_on(scope.pop());
        assert!(error.is_none(), "{error:?}");
        self.read(target.color.texture())
    }

    /// The middle of the picture in stored colors.
    fn draw(&self, view: &CameraView, mesh: &GpuMesh) -> Result<[f32; 4]> {
        let target = RenderTarget::new(&self.device, [1; 2]);
        let scene = SceneBatches {
            surfaces: &[StaticBatch { mesh, parts: None }],
            objects: None,
        };
        let light = SceneLight {
            shadows: false,
            ..Default::default()
        };
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let gpu = (&self.device, &self.queue);
        self.renderer
            .draw(gpu, &self.preview, &target, view, &scene, light)?;
        let error = pollster::block_on(scope.pop());
        assert!(error.is_none(), "{error:?}");
        Ok(self
            .read(target.color.texture())?
            .map(|c| f32::from(c) / 255.))
    }

    /// The bytes of a texture that is a single pixel.
    fn read(&self, texture: &wgpu::Texture) -> Result<[u8; 4]> {
        let pixel = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 4,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &pixel,
                layout: Default::default(),
            },
            texture.size(),
        );
        encoder.map_buffer_on_submit(&pixel, wgpu::MapMode::Read, .., |result| result.unwrap());
        self.queue.submit([encoder.finish()]);
        self.device.poll(wgpu::PollType::wait_indefinitely())?;
        let bytes = pixel.slice(..).get_mapped_range()?;
        Ok(std::array::from_fn(|i| bytes[i]))
    }
}

fn paint(color: [u8; 4]) -> PreparedTexture {
    PreparedTexture {
        size: [4; 2],
        row_pitch: 16,
        layout: PixelLayout::Rgba8,
        data: color.repeat(16),
    }
}

fn camera(eye: [f32; 3]) -> Result<CameraView> {
    CameraView::look_at(eye, [0.; 3], 1., [0.1, 20.])
}

fn front() -> Result<CameraView> {
    camera([0., 0., 5.])
}

fn linear(color: [f32; 4]) -> [f32; 3] {
    std::array::from_fn(|i| color[i].powf(2.2))
}

fn assert_ratio(actual: [f32; 4], plain: [f32; 4], ratio: [f32; 3]) {
    let (actual, plain) = (linear(actual), linear(plain));
    let close = (0..3).all(|i| (actual[i] / plain[i] - ratio[i]).abs() < 0.03);
    assert!(close, "{actual:?} {plain:?} {ratio:?}");
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn occult_skin_is_colder_but_clothes_are_not() -> Result<()> {
    let fixture = Fixture::new()?;
    let look = [(0, OccultSurface::Skin)];
    let shown = |over, skin| -> Result<[[f32; 4]; 4]> {
        let mut mesh = fixture.actor([0.5; 2], SKIN, over, skin)?;
        let view = front()?;
        let plain = fixture.draw(&view, &mesh)?;
        mesh.set_occult(&look, None);
        let occult = fixture.draw(&view, &mesh)?;
        mesh.set_opacity(0.5, [0.; 3]);
        let faded = fixture.draw(&view, &mesh)?;
        mesh.set_opacity(1., [0.; 3]);
        mesh.set_occult(&[], None);
        Ok([plain, occult, faded, fixture.draw(&view, &mesh)?])
    };
    let [plain, occult, faded, back] = shown(CLEAR, true)?;
    assert_ratio(occult, plain, [0.8464, 1.0816, 1.0816]);
    // Half of it over the dark background, and nothing is left afterwards.
    assert!(faded[1] < occult[1] - 0.02, "{faded:?} {occult:?}");
    assert_eq!(back, plain);
    let [plain, occult, ..] = shown(CLOTH, true)?;
    assert_ratio(occult, plain, [1.; 3]);
    // Keeping the garment apart does not change the colors, thin cloth included.
    let thin = [60, 90, 120, 128];
    let (kept, joined) = (shown(thin, true)?[0], shown(thin, false)?[0]);
    assert!(
        (0..3).all(|i| (kept[i] - joined[i]).abs() < 0.005),
        "{kept:?} {joined:?}"
    );
    // A map that does not know its skin keeps the ordinary look.
    let [plain, occult, ..] = shown(CLEAR, false)?;
    assert_eq!(occult, plain);
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn what_covers_the_skin_is_reduced_with_its_map() -> Result<()> {
    let fixture = Fixture::new()?;
    let gpu = (&fixture.device, &fixture.queue);
    let resident = || -> Result<usize> {
        gpu.0.poll(wgpu::PollType::wait_indefinitely())?;
        Ok(fixture.compositor.resident_bytes())
    };
    // Cloth on the first of four rows.
    let mut cloth = paint(CLEAR);
    cloth.data[..16].copy_from_slice(&CLOTH.repeat(4));
    let slot = MaterialSlot {
        part: Tgi {
            type_id: 0,
            group: 0,
            instance: 1,
        },
        variant: None,
        map: Map::Color,
    };
    let recipe = Recipe {
        slot,
        base: &paint(SKIN),
        layers: &[Layer {
            image: Some(&cloth),
            mask: None,
            opacity: 1.,
        }],
    };
    let full = fixture.compositor.compose_skin(gpu.0, gpu.1, &recipe)?;
    assert_eq!(resident()?, 4 * 4 * 4 + 2 * 2);
    let reduced = fixture.compositor.downsample(gpu.0, gpu.1, &full)?;
    drop(full);
    assert_eq!(resident()?, 2 * 2 * 4 + 1);
    let garment = reduced.garment().expect("skin stays skin");
    assert_eq!([garment.width(), garment.height()], [1; 2]);
    let covered = fixture.read(garment)?[0];
    assert!((63..=65).contains(&covered), "{covered}");
    // The smallest size stays.
    let last = fixture.compositor.downsample(gpu.0, gpu.1, &reduced)?;
    let last = fixture.compositor.downsample(gpu.0, gpu.1, &last)?;
    assert_eq!(fixture.read(last.garment().unwrap())?[0], covered);
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn occult_skin_glows_and_ordinary_skin_does_not() -> Result<()> {
    let fixture = Fixture::new()?;
    let curve = || GammaCurve::new([1.; 3]);
    let dark = front()?.with_gamma_curve(curve()?);
    let bloom = front()?.with_gamma_curve(curve()?).with_bloom(false);
    let gain = |over, occult: bool| -> Result<f32> {
        let mut mesh = fixture.actor([0.5; 2], SKIN, over, true)?;
        if occult {
            mesh.set_occult(&[(0, OccultSurface::Skin)], None);
        }
        Ok(fixture.draw(&bloom, &mesh)?[1] - fixture.draw(&dark, &mesh)?[1])
    };
    assert!(gain(CLEAR, false)?.abs() < 0.01);
    assert!(gain(CLOTH, true)?.abs() < 0.01);
    let glow = gain(CLEAR, true)?;
    assert!(glow > 0.03, "{glow}");
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn the_iris_shines_at_whoever_the_eye_looks_at() -> Result<()> {
    let fixture = Fixture::new()?;
    let eye = |uv, view: &CameraView, look: &[(usize, OccultSurface)]| -> Result<[f32; 3]> {
        let mut mesh = fixture.actor(uv, SKIN, CLEAR, false)?;
        mesh.set_occult(look, None);
        Ok(linear(fixture.draw(view, &mesh)?))
    };
    let bright = [(0, OccultSurface::BrightEyes)];
    let (ahead, aside) = (front()?, camera([4., 0., 3.])?);
    // The white of the eye stays.
    let white = eye(WHITE_OF_EYE, &ahead, &[])?;
    let same = eye(WHITE_OF_EYE, &ahead, &bright)?;
    assert!(
        (0..3).all(|i| (white[i] - same[i]).abs() < 0.01),
        "{white:?} {same:?}"
    );
    // The iris takes twice its picture and a little more, in a light that is
    // brighter by one from ahead and hardly at all from the side.
    let base = [140f32, 110., 90.].map(|c| ((c / 255. + 0.055) / 1.055).powf(2.4));
    let plain = eye(IRIS, &ahead, &[])?;
    let shining = eye(IRIS, &ahead, &bright)?;
    let turned = eye(IRIS, &aside, &bright)?;
    for i in 0..3 {
        let light = plain[i] / base[i];
        let picture = 2. * base[i] + 0.05;
        let expected = (picture * (light + 1.)).min(1.);
        assert!(
            (shining[i] - expected).abs() < 0.04,
            "{shining:?} {expected}"
        );
        // The cosine of 53 degrees, to the eighth power.
        let expected = (picture * (light + 0.6f32.powi(8))).min(1.);
        assert!((turned[i] - expected).abs() < 0.04, "{turned:?} {expected}");
    }
    Ok(())
}

/// The depth of a fading Sim and its bright eyes come from two vertex programs.
#[test]
#[ignore = "requires a local wgpu adapter"]
fn bright_eyes_of_a_fading_sim_are_not_hidden_by_their_own_depth() -> Result<()> {
    let fixture = Fixture::new()?;
    let mut mesh = fixture.actor(IRIS, SKIN, CLEAR, false)?;
    mesh.set_opacity(0.5, [0.; 3]);
    for step in 0..40 {
        let angle = step as f32 * 0.05 - 1.;
        let view = camera([5.3 * angle.sin(), 0.37 * angle, 5.3 * angle.cos()])?;
        mesh.set_occult(&[], None);
        let plain = fixture.draw(&view, &mesh)?;
        mesh.set_occult(&[(0, OccultSurface::BrightEyes)], None);
        let bright = fixture.draw(&view, &mesh)?;
        assert!(bright[1] > plain[1] + 0.02, "{angle}: {bright:?} {plain:?}");
    }
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn the_eyes_of_an_alien_are_black() -> Result<()> {
    let fixture = Fixture::new()?;
    for uv in [IRIS, WHITE_OF_EYE] {
        let mut mesh = fixture.actor(uv, SKIN, CLEAR, false)?;
        mesh.set_occult(&[(0, OccultSurface::BlackEyes)], None);
        assert_eq!(fixture.draw(&front()?, &mesh)?[..3], [0.; 3]);
    }
    Ok(())
}

/// Writes one register as the color.
fn shown(register: u32) -> [u32; 3] {
    [0x0200_0001, 0x800f_0800, register]
}

/// Writes a color as it is.
fn constant([x, y, z]: [f32; 3]) -> Vec<u32> {
    let value = [x, y, z, 1.].map(f32::to_bits);
    [&[0x0500_0051, 0xa00f_0000], &value[..], &shown(0xa0e4_0000)].concat()
}

/// Samples the picture of the part at a texture register.
fn sampled(place: u32, register: u32) -> Vec<u32> {
    let sample = [0x0300_0042, 0x800f_0000, 0xb0e4_0000 | place, 0xa0e4_0800];
    [&sample[..], &shown(register)].concat()
}

fn assert_close(actual: [u8; 4], expected: [u8; 4]) {
    let close = (0..4).all(|i| actual[i].abs_diff(expected[i]) <= 2);
    assert!(close, "{actual:?} {expected:?}");
}

/// The eyes name their places on the map of the whole Sim but show the picture
/// of the face, and shine to where the posed head looks.
#[test]
#[ignore = "requires a local wgpu adapter"]
fn the_eyes_of_a_portrait_find_the_iris_and_look_ahead() -> Result<()> {
    const EYES: PortraitSurface = PortraitSurface::Eyes;
    let fixture = Fixture::new()?;
    // The quarter of the face with the iris is skin, the rest is cloth.
    let mut face = paint(CLOTH);
    face.size = [16; 2];
    face.row_pitch = 64;
    face.data = (0..256)
        .flat_map(|i| if i % 16 < 8 && i >= 128 { SKIN } else { CLOTH })
        .collect();
    let normal = Vec3::new(-0.6, 0., 0.8);
    let (mesh, materials, images) = fixture.parts(IRIS, normal.into(), &face, CLEAR, false)?;
    let pipeline = SkinningPipeline::new(&fixture.device)?;
    let (mut mesh, skin) = pipeline.upload(
        &fixture.device,
        &fixture.preview,
        &mesh,
        (&materials, &images),
        &[Influence::new([0; 4], [1., 0., 0., 0.], 1)?; 4],
        1,
    )?;
    let turn = Mat4::from_rotation_y(0.5);
    pipeline.dispatch(&fixture.device, &fixture.queue, &skin, &[turn])?;
    let mut shows = |words: &[u32]| fixture.portrait(&mut mesh, Some(&skin), EYES, words);
    let place = shows(&shown(0xb0e4_0000))?;
    assert_close(place, shows(&constant([0.5215, 0.455, 0.]))?);
    let forward = turn.transform_vector3(Vec3::Z);
    let leaning = 0.6 * forward + 0.4 * turn.transform_vector3(normal);
    let mirrored = (2. * forward.dot(leaning) * forward - leaning).normalize();
    let gaze = shows(&shown(0xb0e4_0006))?;
    assert_close(gaze, shows(&constant(mirrored.into()))?);
    let picture = shows(&sampled(0, 0x80e4_0000))?;
    let mut plain = fixture.actor(IRIS, SKIN, CLEAR, false)?;
    let expected = fixture.portrait(&mut plain, None, EYES, &sampled(0, 0x80e4_0000))?;
    assert_close(picture, expected);
    Ok(())
}

/// The program of the skin asks the picture for what covers it.
#[test]
#[ignore = "requires a local wgpu adapter"]
fn the_skin_of_a_portrait_knows_what_covers_it() -> Result<()> {
    let fixture = Fixture::new()?;
    let covered = |over, skin| -> Result<[[u8; 4]; 2]> {
        let mut mesh = fixture.actor([0.5; 2], SKIN, over, skin)?;
        let mut shows =
            |words: &[u32]| fixture.portrait(&mut mesh, None, PortraitSurface::Skin, words);
        // The alpha of the sample, then its color.
        Ok([
            shows(&sampled(1, 0x80ff_0000))?,
            shows(&sampled(1, 0x80e4_0000))?,
        ])
    };
    let [bare, color] = covered(CLEAR, true)?;
    assert_eq!(bare, [0, 0, 0, 255]);
    assert_eq!(covered(CLOTH, true)?[0], [255; 4]);
    // A map that does not know its skin keeps the alpha and the color it had.
    assert_eq!(covered(CLEAR, false)?, [[255; 4], color]);
    Ok(())
}

/// The warm light of a picture tints bare skin and nothing that covers it.
#[test]
#[ignore = "requires a local wgpu adapter"]
fn a_portrait_warms_bare_skin_only() -> Result<()> {
    let fixture = Fixture::new()?;
    let view = front()?;
    let shows = |over, skin| -> Result<[[u8; 4]; 2]> {
        let mut mesh = fixture.actor([0.5; 2], SKIN, over, skin)?;
        let draw = |mesh: &GpuMesh| {
            let target = RenderTarget::new(&fixture.device, [1; 2]);
            let models = [(mesh, None)];
            fixture.preview.draw_group_portrait(
                &fixture.device,
                &fixture.queue,
                &target,
                &models,
                &view,
            )?;
            fixture.read(target.color.texture())
        };
        let plain = draw(&mesh)?;
        let program = PortraitProgram::warm_skin();
        fixture
            .preview
            .set_portrait_effect(&fixture.device, &mut mesh, 0, &program, None)?;
        Ok([plain, draw(&mesh)?])
    };
    let [plain, warm] = shows(CLEAR, true)?;
    let tinted = |i: usize, tint: f32| {
        let linear = (f32::from(plain[i]) / 255.).powf(2.2) * tint;
        (linear.powf(1. / 2.2) * 255.).round() as u8
    };
    let expected = [tinted(0, 1.12), tinted(1, 0.96), tinted(2, 0.92), 255];
    assert_ne!(plain, warm);
    assert_close(warm, expected);
    for (over, skin) in [(CLOTH, true), (CLEAR, false)] {
        let [plain, warm] = shows(over, skin)?;
        assert_eq!(plain, warm);
    }
    Ok(())
}
