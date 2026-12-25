//! Ghosts show the finished scene behind them, bent, tinted and with a rim.
use anyhow::Result;
use oh_formats::rcol::{Mesh, MeshPart};
use oh_render::preview::{
    prepare_mesh, wgpu, CameraView, CascadeSettings, GammaCurve, GhostFrame, GhostMaterial,
    GhostSurface, GpuImage, GpuMesh, PixelLayout, PreparedTexture, PreviewRenderer, RenderTarget,
    SceneBatches, SceneLight, SceneRenderer, StaticBatch,
};

const BLUE: [u8; 4] = [20, 20, 220, 255];
const GREEN: [u8; 4] = [20, 220, 20, 255];
const RED: [u8; 4] = [220, 20, 20, 255];
const TOWARD_CAMERA: [f32; 3] = [0., 0., 1.];
const SIDEWAYS: [f32; 3] = [1., 0., 0.];
const LUMA: [f32; 3] = [0.3, 0.59, 0.11];

/// One upright square of an actor.
#[derive(Clone, Copy)]
struct Layer {
    paint: [u8; 4],
    z: f32,
    normal: [f32; 3],
}

fn layer(paint: [u8; 4], z: f32, normal: [f32; 3]) -> Layer {
    Layer { paint, z, normal }
}

struct Fixture {
    device: wgpu::Device,
    queue: wgpu::Queue,
    preview: PreviewRenderer,
    renderer: SceneRenderer,
    /// Noise that moves nothing.
    calm: GpuImage,
}

impl Fixture {
    fn new() -> Result<Self> {
        let gpu = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(gpu.request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let preview = PreviewRenderer::new(&device, &queue);
        let renderer = SceneRenderer::new(&device, &preview, CascadeSettings::default())?;
        let calm = preview.upload_ghost_noise(&device, &queue, &paint([128; 4]));
        Ok(Self {
            device,
            queue,
            preview,
            renderer,
            calm,
        })
    }

    /// Two meter squares, each a part of its own.
    fn actor(&self, layers: &[Layer]) -> Result<GpuMesh> {
        let mut mesh = Mesh::default();
        for (index, layer) in layers.iter().enumerate() {
            let first = mesh.positions.len() as u32;
            for (x, y) in [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)] {
                mesh.positions.push([x, y, layer.z]);
                mesh.normals.push(layer.normal);
                mesh.uvs.push([0.5; 2]);
            }
            let start = mesh.indices.len();
            mesh.indices.extend([0, 1, 2, 0, 2, 3].map(|i| first + i));
            mesh.parts.push(MeshPart {
                name: index as u32,
                flags: 0,
                indices: start..start + 6,
                materials: Vec::new(),
                textures: Vec::new(),
            });
            mesh.part_shaders.push(None);
        }
        let images: Vec<_> = layers.iter().map(|layer| paint(layer.paint)).collect();
        let images = self
            .preview
            .upload_images(&self.device, &self.queue, &images);
        let parts: Vec<_> = (0..layers.len()).map(Some).collect();
        self.preview
            .upload(&self.device, &prepare_mesh(&mesh)?, &images, &parts)
    }

    /// An actor of one part that stands two meters below the middle of the
    /// picture, so that it is all there.
    fn ghost(
        &self,
        layer: Layer,
        surface: GhostSurface,
        material: GhostMaterial,
    ) -> Result<GpuMesh> {
        let mut mesh = self.actor(&[layer])?;
        mesh.set_opacity(1., [0., -2., 0.]);
        mesh.set_ghost(&self.device, material, &self.calm, &[(0, surface)], None);
        Ok(mesh)
    }

    fn draw(&self, view: &CameraView, meshes: &[&GpuMesh], light: SceneLight) -> Result<[f32; 4]> {
        let target = RenderTarget::new(&self.device, [1; 2]);
        let surfaces: Vec<_> = meshes
            .iter()
            .map(|mesh| StaticBatch { mesh, parts: None })
            .collect();
        let scene = SceneBatches {
            surfaces: &surfaces,
            objects: None,
        };
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let gpu = (&self.device, &self.queue);
        self.renderer
            .draw(gpu, &self.preview, &target, view, &scene, light)?;
        let error = pollster::block_on(scope.pop());
        assert!(error.is_none(), "{error:?}");
        let pixel = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 4,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            target.color.texture().as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &pixel,
                layout: Default::default(),
            },
            target.color.texture().size(),
        );
        encoder.map_buffer_on_submit(&pixel, wgpu::MapMode::Read, .., |result| result.unwrap());
        self.queue.submit([encoder.finish()]);
        self.device.poll(wgpu::PollType::wait_indefinitely())?;
        let bytes = pixel.slice(..).get_mapped_range()?;
        Ok(std::array::from_fn(|i| f32::from(bytes[i]) / 255.))
    }

    fn front(&self, meshes: &[&GpuMesh]) -> Result<[f32; 4]> {
        let light = SceneLight {
            shadows: false,
            ..Default::default()
        };
        self.draw(&front()?, meshes, light)
    }
}

fn paint(color: [u8; 4]) -> PreparedTexture {
    PreparedTexture {
        size: [1; 2],
        row_pitch: 4,
        layout: PixelLayout::Rgba8,
        data: color.to_vec(),
    }
}

fn front() -> Result<CameraView> {
    CameraView::look_at([0., 0., 5.], [0.; 3], 1., [0.1, 20.])
}

/// No noise and no bending, the scene behind turned to a greenish gray.
fn plain() -> GhostMaterial {
    GhostMaterial {
        colors: [[0.9, 0.1, 0.4], [0.9, 0.1, 0.4]],
        filter: [1., 0., 0., 0.],
        noise: [0.; 4],
        filter_color: [0.4, 0.8, 0.5],
        lift: 0.,
        fur_scale: 1.,
    }
}

fn linear(color: [f32; 4]) -> [f32; 3] {
    std::array::from_fn(|i| color[i].powf(2.2))
}

fn mix(back: [f32; 3], front: [f32; 3], amount: f32) -> [f32; 3] {
    std::array::from_fn(|i| back[i] * (1. - amount) + front[i] * amount)
}

/// Compares a drawn pixel with linear colors.
fn assert_linear(actual: [f32; 4], expected: [f32; 3]) {
    let expected = expected.map(|value| value.max(0.).powf(1. / 2.2));
    let close = (0..3).all(|i| (actual[i] - expected[i]).abs() < 0.015);
    assert!(close, "{actual:?} {expected:?}");
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn a_ghost_shows_the_tinted_scene_inside_a_colored_rim() -> Result<()> {
    let fixture = Fixture::new()?;
    let wall = fixture.actor(&[layer(BLUE, -1., TOWARD_CAMERA)])?;
    let back = linear(fixture.front(&[&wall])?);
    let gray: f32 = (0..3).map(|i| back[i] * LUMA[i]).sum();
    let tinted = plain().filter_color.map(|value| value * gray);

    // Seen from the front it is the scene, a quarter brighter where the clothes
    // are white. The order of the meshes does not matter.
    let white = layer([255; 4], 0., TOWARD_CAMERA);
    let mut ghost = fixture.ghost(white, GhostSurface::Body, plain())?;
    for meshes in [[&wall, &ghost], [&ghost, &wall]] {
        assert_linear(fixture.front(&meshes)?, tinted.map(|value| value * 1.25));
    }
    // A fading ghost gives the scene its colors back.
    ghost.set_opacity(0.5, [0., -2., 0.]);
    let faded = mix(back, tinted, 0.5).map(|value| value * 1.25);
    assert_linear(fixture.front(&[&wall, &ghost])?, faded);
    // At the height of its feet there is no ghost.
    ghost.set_opacity(1., [0., 0., 0.]);
    assert_linear(fixture.front(&[&wall, &ghost])?, back);

    // A surface seen from the side is all rim, and a part of it while it fades.
    let side = layer([255; 4], 0., SIDEWAYS);
    let mut ghost = fixture.ghost(side, GhostSurface::Body, plain())?;
    let rim = plain().colors[0];
    assert_linear(fixture.front(&[&wall, &ghost])?, rim);
    ghost.set_opacity(0.5, [0., -2., 0.]);
    let behind = mix(back, tinted, 0.5).map(|value| value * 1.25);
    assert_linear(fixture.front(&[&wall, &ghost])?, mix(behind, rim, 0.5));
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn ghosts_show_fading_actors_but_not_one_another() -> Result<()> {
    let fixture = Fixture::new()?;
    let wall = fixture.actor(&[layer(BLUE, -1., TOWARD_CAMERA)])?;
    let clear = GhostMaterial {
        filter: [0.; 4],
        ..plain()
    };
    // Three quarters of gray leave the scene as bright as it is.
    let skin = |z| layer([224, 224, 224, 255], z, TOWARD_CAMERA);
    let near = fixture.ghost(skin(0.5), GhostSurface::Body, clear)?;
    let alone = fixture.front(&[&wall, &near])?;
    assert_linear(alone, linear(fixture.front(&[&wall])?));

    let far = fixture.ghost(layer(RED, 0., SIDEWAYS), GhostSurface::Body, plain())?;
    assert_ne!(fixture.front(&[&wall, &far])?, alone);
    for meshes in [[&wall, &near, &far], [&wall, &far, &near]] {
        assert_eq!(fixture.front(&meshes)?, alone);
    }
    let mut fading = fixture.actor(&[layer(GREEN, 0., TOWARD_CAMERA)])?;
    fading.set_opacity(0.5, [0.; 3]);
    let mixed = fixture.front(&[&wall, &fading])?;
    assert!(mixed[1] > alone[1] + 0.2, "{mixed:?} {alone:?}");
    assert_linear(fixture.front(&[&wall, &near, &fading])?, linear(mixed));
    // A solid thing in front of a ghost hides it.
    let cover = fixture.actor(&[layer(RED, 1., TOWARD_CAMERA)])?;
    let red = fixture.front(&[&cover])?;
    assert_eq!(fixture.front(&[&near, &cover, &wall])?, red);
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn hair_and_eyes_of_a_ghost_have_a_look_of_their_own() -> Result<()> {
    let fixture = Fixture::new()?;
    let wall = fixture.actor(&[layer(BLUE, -1., TOWARD_CAMERA)])?;
    let back = linear(fixture.front(&[&wall])?);
    let color = plain().colors[1];

    let strand = layer([255; 4], 0., TOWARD_CAMERA);
    let mut hair = fixture.ghost(strand, GhostSurface::Hair, plain())?;
    assert_linear(fixture.front(&[&wall, &hair])?, mix(back, color, 0.25));
    hair.set_opacity(0.5, [0., -2., 0.]);
    assert_linear(fixture.front(&[&wall, &hair])?, mix(back, color, 0.125));
    let gap = layer([255, 255, 255, 60], 0., TOWARD_CAMERA);
    let gap = fixture.ghost(gap, GhostSurface::Hair, plain())?;
    assert_linear(fixture.front(&[&wall, &gap])?, back);

    // The middle of an eye shines, the rest is gray.
    for (normal, light) in [(TOWARD_CAMERA, 0.825), (SIDEWAYS, 0.5)] {
        let eye = layer(GREEN, 0., normal);
        let mut eye = fixture.ghost(eye, GhostSurface::Eyes, plain())?;
        assert_linear(fixture.front(&[&wall, &eye])?, [light; 3]);
        eye.set_opacity(0.5, [0., -2., 0.]);
        assert_linear(fixture.front(&[&wall, &eye])?, mix(back, [light; 3], 0.5));
    }
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn the_noise_climbs_over_a_ghost_and_frays_its_rim() -> Result<()> {
    let fixture = Fixture::new()?;
    let wall = fixture.actor(&[layer(BLUE, -1., TOWARD_CAMERA)])?;
    // The upper half of a tile thickens the rim, the lower half thins it.
    let noise = PreparedTexture {
        size: [1, 2],
        row_pitch: 4,
        layout: PixelLayout::Rgba8,
        data: [[0u8; 4], [255; 4]].concat(),
    };
    let noise = fixture
        .preview
        .upload_ghost_noise(&fixture.device, &fixture.queue, &noise);
    let material = GhostMaterial {
        filter: [1., 0., 0., 1.],
        noise: [0., 0.5, 1., 0.],
        ..plain()
    };
    let mut ghost = fixture.actor(&[layer([255; 4], 0., TOWARD_CAMERA)])?;
    ghost.set_opacity(1., [0., -2., 0.]);
    let parts = [(0, GhostSurface::Body)];
    ghost.set_ghost(&fixture.device, material, &noise, &parts, None);
    let mut at = |game_seconds| {
        ghost.set_ghost_frame(GhostFrame {
            game_seconds,
            ..Default::default()
        });
        fixture.front(&[&wall, &ghost])
    };
    // The picture shows two meters above the feet: a whole tile, whose quarter
    // passes in half a second.
    let (thin, thick) = (at(0.5)?, at(1.5)?);
    assert_linear(thick, material.colors[0]);
    assert!(thin[0] < thick[0] - 0.3, "{thin:?} {thick:?}");
    assert_eq!(at(2.5)?, thin);
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn other_parts_and_the_shadow_stay_and_a_revived_actor_is_solid_again() -> Result<()> {
    let fixture = Fixture::new()?;
    let wall = fixture.actor(&[layer(BLUE, -1., TOWARD_CAMERA)])?;
    let body = [
        layer(GREEN, 0., TOWARD_CAMERA),
        layer(RED, 0.2, TOWARD_CAMERA),
    ];
    let mut actor = fixture.actor(&body)?;
    actor.set_sim(&[], &[]);
    let solid = fixture.front(&[&wall, &actor])?;
    assert!(solid[0] > solid[1] + 0.3, "{solid:?}");
    let mut turn = |parts: &[(usize, GhostSurface)]| {
        actor.set_ghost(&fixture.device, plain(), &fixture.calm, parts, None);
        actor.set_opacity(1., [0., -2., 0.]);
        let pixel = fixture.front(&[&wall, &actor]);
        actor.clear_ghost();
        assert_eq!(fixture.front(&[&wall, &actor])?, solid);
        pixel
    };
    let all = turn(&[(0, GhostSurface::Body), (1, GhostSurface::Body)])?;
    assert!(all[1] > all[0], "{all:?}");
    assert_eq!(turn(&[(0, GhostSurface::Body)])?, solid);
    // The green part keeps its own material and is seen through the red one.
    let through = turn(&[(1, GhostSurface::Body)])?;
    assert!(through[1] > all[1] + 0.05, "{through:?} {all:?}");

    // The ground beside the actor lies in its shadow.
    let mut ground = Mesh {
        positions: vec![[-6., 0., 6.], [6., 0., 6.], [6., 0., -6.], [-6., 0., -6.]],
        normals: vec![[0., 1., 0.]; 4],
        uvs: vec![[0.5; 2]; 4],
        indices: vec![0, 1, 2, 0, 2, 3],
        ..Default::default()
    };
    let upload = |mesh: &Mesh| {
        let images =
            fixture
                .preview
                .upload_images(&fixture.device, &fixture.queue, &[paint([200; 4])]);
        fixture
            .preview
            .upload(&fixture.device, &prepare_mesh(mesh)?, &images, &[Some(0)])
    };
    let floor = upload(&ground)?;
    for position in &mut ground.positions {
        *position = [position[0] * 0.05, 1., position[2] * 0.05];
    }
    let mut hat = upload(&ground)?;
    let view = CameraView::look_at([-0.75, 6., 0.01], [-0.75, 0., 0.], 1., [0.1, 20.])?;
    let light = SceneLight {
        toward_light: [0.6, 0.8, 0.],
        ..Default::default()
    };
    let lit = fixture.draw(&view, &[&floor], light)?;
    let shaded = fixture.draw(&view, &[&floor, &hat], light)?;
    assert!(shaded[0] < lit[0] - 0.05, "{lit:?} {shaded:?}");
    let parts = [(0, GhostSurface::Body)];
    hat.set_ghost(&fixture.device, plain(), &fixture.calm, &parts, None);
    assert_eq!(fixture.draw(&view, &[&floor, &hat], light)?, shaded);
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn only_the_rim_of_a_ghost_glows() -> Result<()> {
    let fixture = Fixture::new()?;
    let view = front()?
        .with_gamma_curve(GammaCurve::new([1.; 3])?)
        .with_bloom(false);
    let light = SceneLight {
        shadows: false,
        ..Default::default()
    };
    let wall = fixture.actor(&[layer(BLUE, -1., TOWARD_CAMERA)])?;
    let bright = GhostMaterial {
        colors: [[0.6; 3]; 2],
        ..plain()
    };
    let mut draws = Vec::new();
    for view in [&view, &front()?.with_gamma_curve(GammaCurve::new([1.; 3])?)] {
        for normal in [TOWARD_CAMERA, SIDEWAYS] {
            let ghost = layer([255; 4], 0., normal);
            let ghost = fixture.ghost(ghost, GhostSurface::Body, bright)?;
            draws.push(fixture.draw(view, &[&wall, &ghost], light)?);
        }
    }
    let [inner, rim, inner_plain, rim_plain] = draws[..] else {
        unreachable!()
    };
    assert_eq!(inner[..3], inner_plain[..3]);
    assert!(rim[0] > rim_plain[0] + 0.05, "{rim:?} {rim_plain:?}");
    Ok(())
}
