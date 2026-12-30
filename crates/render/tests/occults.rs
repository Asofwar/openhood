//! What the skin and eyes of occult Sims look like in the lit scene.
use anyhow::Result;
use oh_dbpf::Tgi;
use oh_formats::rcol::{Mesh, MeshPart};
use oh_render::{
    character_material::{Compositor, Layer, Map, MaterialSlot, Recipe},
    preview::{
        prepare_mesh, wgpu, CameraView, CascadeSettings, GammaCurve, GpuMesh, OccultSurface,
        PixelLayout, PreparedTexture, PreviewRenderer, RenderTarget, SceneBatches, SceneLight,
        SceneRenderer, StaticBatch,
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
        let gpu = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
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
        let mesh = Mesh {
            positions: vec![[-1., -1., 0.], [1., -1., 0.], [1., 1., 0.], [-1., 1., 0.]],
            normals: vec![[0., 0., 1.]; 4],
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
            base: &paint(base),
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
        let mut mesh =
            self.preview
                .upload(&self.device, &prepare_mesh(&mesh)?, &materials, &images)?;
        mesh.set_sim(&[], &[]);
        Ok(mesh)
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
