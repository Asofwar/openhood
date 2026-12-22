//! Fading characters and objects are mixed with the scene as a whole.
use anyhow::Result;
use oh_formats::rcol::{Mesh, MeshPart};
use oh_render::preview::{
    prepare_mesh, wgpu, CameraView, CascadeSettings, GpuMesh, Instance, InstanceBatch,
    InstanceBuffer, PixelLayout, PreparedTexture, PreviewRenderer, RenderTarget, SceneBatches,
    SceneInstances, SceneLight, SceneRenderer, StaticBatch,
};

const GREEN: usize = 1;

struct Fixture {
    device: wgpu::Device,
    queue: wgpu::Queue,
    preview: PreviewRenderer,
    renderer: SceneRenderer,
}

impl Fixture {
    fn new() -> Result<Self> {
        let gpu = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(gpu.request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let preview = PreviewRenderer::new(&device, &queue);
        let renderer = SceneRenderer::new(&device, &preview, CascadeSettings::default())?;
        Ok(Self {
            device,
            queue,
            preview,
            renderer,
        })
    }

    /// Squares facing +Z or +Y, each with a colour and a distance along that
    /// axis. Their order in the mesh is the order they are drawn in.
    fn squares(&self, axis: usize, half: f32, layers: &[([u8; 4], f32)]) -> Result<GpuMesh> {
        self.sides(axis, half, layers, None)
    }

    /// Squares like above. The one with the number `turned` shows its back.
    fn sides(
        &self,
        axis: usize,
        half: f32,
        layers: &[([u8; 4], f32)],
        turned: Option<usize>,
    ) -> Result<GpuMesh> {
        let mut mesh = Mesh::default();
        let mut images = Vec::new();
        for (index, &(color, at)) in layers.iter().enumerate() {
            let first = mesh.positions.len() as u32;
            for (u, v) in [(-half, -half), (half, -half), (half, half), (-half, half)] {
                mesh.positions
                    .push(if axis == 1 { [u, at, -v] } else { [u, v, at] });
                mesh.normals
                    .push(std::array::from_fn(|i| f32::from(u8::from(i == axis))));
                mesh.uvs.push([0.5; 2]);
            }
            let start = mesh.indices.len();
            let corners = if turned == Some(index) {
                [0, 2, 1, 0, 3, 2]
            } else {
                [0, 1, 2, 0, 2, 3]
            };
            mesh.indices.extend(corners.map(|i| first + i));
            mesh.parts.push(MeshPart {
                name: index as u32,
                flags: 0,
                indices: start..start + 6,
                materials: Vec::new(),
                textures: Vec::new(),
            });
            mesh.part_shaders.push(None);
            images.push(PreparedTexture {
                size: [1; 2],
                row_pitch: 4,
                layout: PixelLayout::Rgba8,
                data: color.to_vec(),
            });
        }
        let images = self
            .preview
            .upload_images(&self.device, &self.queue, &images);
        let parts: Vec<_> = (0..layers.len()).map(Some).collect();
        self.preview
            .upload(&self.device, &prepare_mesh(&mesh)?, &images, &parts)
    }

    fn pixel(
        &self,
        view: &CameraView,
        meshes: &[&GpuMesh],
        objects: Option<SceneInstances<'_>>,
        light: SceneLight,
    ) -> Result<[f32; 3]> {
        let target = RenderTarget::new(&self.device, [1; 2]);
        let surfaces: Vec<_> = meshes
            .iter()
            .map(|mesh| StaticBatch { mesh, parts: None })
            .collect();
        let scene = SceneBatches {
            surfaces: &surfaces,
            objects,
        };
        let gpu = (&self.device, &self.queue);
        self.renderer
            .draw(gpu, &self.preview, &target, view, &scene, light)?;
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
}

fn front() -> Result<CameraView> {
    CameraView::look_at([0., 0., 5.], [0.; 3], 1., [0.1, 20.])
}

fn unlit() -> SceneLight {
    SceneLight {
        shadows: false,
        ..Default::default()
    }
}

fn mix(back: [f32; 3], front: [f32; 3], opacity: f32) -> [f32; 3] {
    std::array::from_fn(|i| back[i] * (1. - opacity) + front[i] * opacity)
}

fn assert_close(actual: [f32; 3], expected: [f32; 3]) {
    let close = (0..3).all(|i| (actual[i] - expected[i]).abs() < 0.015);
    assert!(close, "{actual:?} {expected:?}");
}

const RED_PAINT: [u8; 4] = [220, 20, 20, 255];
const GREEN_PAINT: [u8; 4] = [20, 220, 20, 255];
const BLUE_PAINT: [u8; 4] = [20, 20, 220, 255];

#[test]
#[ignore = "requires a local wgpu adapter"]
fn only_the_nearest_surface_of_a_fading_actor_is_mixed_with_the_scene() -> Result<()> {
    let fixture = Fixture::new()?;
    let view = front()?;
    let draw = |meshes: &[&GpuMesh]| fixture.pixel(&view, meshes, None, unlit());
    let wall = fixture.squares(2, 2., &[(BLUE_PAINT, -1.)])?;
    // The green body lies under the red clothes and is drawn before them. The
    // hole in the nearest layer must not hide what is behind it. The blue
    // lining lies exactly on the clothes, like the inner side of some hair.
    let hole = [255, 255, 255, 0];
    let layers = [
        (GREEN_PAINT, 0.),
        (BLUE_PAINT, 0.2),
        (RED_PAINT, 0.2),
        (hole, 0.4),
    ];
    let mut actor = fixture.sides(2, 1., &layers, Some(1))?;
    let (back, solid) = (draw(&[&wall])?, draw(&[&wall, &actor])?);
    assert!(solid[0] > solid[GREEN] + 0.3, "{solid:?}");
    for opacity in [0.25, 0.75] {
        actor.set_opacity(opacity, [0.; 3]);
        assert_close(draw(&[&actor, &wall])?, mix(back, solid, opacity));
    }
    actor.set_opacity(0.999, [0.; 3]);
    assert_eq!(draw(&[&wall, &actor])?, solid);
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn an_actor_shows_only_its_front_faces() -> Result<()> {
    let fixture = Fixture::new()?;
    let view = front()?;
    let draw = |meshes: &[&GpuMesh]| fixture.pixel(&view, meshes, None, unlit());
    let wall = fixture.squares(2, 2., &[(BLUE_PAINT, -1.)])?;
    let cover = fixture.squares(2, 1., &[(RED_PAINT, 0.)])?;
    let (back, red) = (draw(&[&wall])?, draw(&[&wall, &cover])?);
    // Like some hair, the cover has an inner side in the same place, drawn last.
    // A back face in front of it, like the far side of a collar, hides nothing.
    for (layers, expected) in [
        (&[(RED_PAINT, 0.), (GREEN_PAINT, 0.)][..], red),
        (&[(RED_PAINT, 0.), (GREEN_PAINT, 0.5)], red),
    ] {
        let mut actor = fixture.sides(2, 1., layers, Some(1))?;
        actor.set_sim(&[], &[]);
        assert_eq!(draw(&[&wall, &actor])?, expected);
        actor.set_opacity(0.5, [0.; 3]);
        assert_close(draw(&[&wall, &actor])?, mix(back, expected, 0.5));
    }
    // Eyelashes keep both sides.
    let mut lash = fixture.sides(2, 1., &[(RED_PAINT, 0.)], Some(0))?;
    lash.set_sim(&[], &[0]);
    let solid = draw(&[&wall, &lash])?;
    assert_ne!(solid, back);
    lash.set_opacity(0.5, [0.; 3]);
    assert_close(draw(&[&wall, &lash])?, mix(back, solid, 0.5));
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn the_edges_of_hair_are_mixed_with_the_scene_until_the_actor_fades() -> Result<()> {
    let fixture = Fixture::new()?;
    let view = front()?;
    let draw = |meshes: &[&GpuMesh]| fixture.pixel(&view, meshes, None, unlit());
    let wall = fixture.squares(2, 2., &[(BLUE_PAINT, -1.)])?;
    let cover = fixture.squares(2, 1., &[(RED_PAINT, 0.)])?;
    let (back, red) = (draw(&[&wall])?, draw(&[&cover])?);
    let [r, g, b, _] = RED_PAINT;
    let far = fixture.squares(2, 1., &[(GREEN_PAINT, -0.5)])?;
    for (alpha, solid, fading) in [
        (255, red, mix(back, red, 0.5)),
        (254, red, mix(back, red, 0.5)),
        (102, mix(back, red, 0.4), back),
    ] {
        let mut actor = fixture.squares(2, 1., &[([r, g, b, alpha], 0.)])?;
        actor.set_sim(&[0], &[]);
        // The scene behind the hair may come after it.
        assert_close(draw(&[&actor, &wall])?, solid);
        actor.set_opacity(0.5, [0.; 3]);
        assert_close(draw(&[&actor, &wall])?, fading);
    }
    // The edges lie over another actor that fades behind them.
    let mut far = far;
    let green = draw(&[&far])?;
    far.set_opacity(0.5, [0., 0., -0.5]);
    let mut actor = fixture.squares(2, 1., &[([r, g, b, 102], 0.)])?;
    actor.set_sim(&[0], &[]);
    let expected = mix(mix(back, green, 0.5), red, 0.4);
    assert_close(draw(&[&wall, &actor, &far])?, expected);
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn fading_actors_and_trees_are_mixed_from_far_to_near() -> Result<()> {
    let fixture = Fixture::new()?;
    let view = front()?;
    let draw = |meshes: &[&GpuMesh]| fixture.pixel(&view, meshes, None, unlit());
    let wall = fixture.squares(2, 2., &[(BLUE_PAINT, -1.)])?;
    let mut far = fixture.squares(2, 1., &[(GREEN_PAINT, 0.)])?;
    let mut near = fixture.squares(2, 1., &[(RED_PAINT, 1.)])?;
    let back = draw(&[&wall])?;
    let (green, red) = (draw(&[&far])?, draw(&[&near])?);
    far.set_opacity(0.5, [0.; 3]);
    near.set_opacity(0.5, [0., 0., 1.]);
    let expected = mix(mix(back, green, 0.5), red, 0.5);
    assert_close(draw(&[&wall, &near, &far])?, expected);
    assert_close(draw(&[&wall, &far, &near])?, expected);

    // A tree stands between the two actors, then in front of both.
    let tree = fixture.squares(2, 1., &[([200, 200, 200, 255], 0.)])?;
    let grey = draw(&[&tree])?;
    let mut stream = InstanceBuffer::new(&fixture.device, 1)?;
    stream.enable_billboards(&fixture.device)?;
    for (z, expected) in [
        (0.5, mix(mix(mix(back, green, 0.5), grey, 0.5), red, 0.5)),
        (1.5, mix(expected, grey, 0.5)),
    ] {
        let objects = SceneInstances {
            buffer: &stream,
            transforms: &[Instance::new([0., 0., z], 1., 0.)],
            batches: &[InstanceBatch {
                mesh: &tree,
                instances: 0..1,
                opacity: 0.5,
            }],
            individual_draws: false,
        };
        let meshes = [&wall, &near, &far];
        let pixel = fixture.pixel(&view, &meshes, Some(objects), unlit())?;
        assert_close(pixel, expected);
    }
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn an_actor_loses_its_shadow_only_at_the_end_of_its_fade() -> Result<()> {
    let fixture = Fixture::new()?;
    // The camera looks down on the ground beside the actor, where its shadow falls.
    let view = CameraView::look_at([-0.75, 6., 0.01], [-0.75, 0., 0.], 1., [0.1, 20.])?;
    let light = SceneLight {
        toward_light: [0.6, 0.8, 0.],
        ..Default::default()
    };
    let ground = fixture.squares(1, 6., &[([200, 200, 200, 255], 0.)])?;
    let mut actor = fixture.squares(1, 0.3, &[(RED_PAINT, 1.)])?;
    let draw = |meshes: &[&GpuMesh]| fixture.pixel(&view, meshes, None, light);
    let (lit, shaded) = (draw(&[&ground])?, draw(&[&ground, &actor])?);
    assert!(shaded[0] < lit[0] - 0.05, "{lit:?} {shaded:?}");
    actor.set_opacity(0.02, [0., 1., 0.]);
    assert_eq!(draw(&[&ground, &actor])?, shaded);
    actor.set_opacity(0.01, [0., 1., 0.]);
    assert_eq!(draw(&[&ground, &actor])?, lit);
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn a_fading_object_is_mixed_as_a_whole_in_the_order_of_the_actors() -> Result<()> {
    let fixture = Fixture::new()?;
    let view = front()?;
    let wall = fixture.squares(2, 2., &[(BLUE_PAINT, -1.)])?;
    // The green inside of the item is drawn before its red cover.
    let item = fixture.squares(2, 1., &[(GREEN_PAINT, 0.), (RED_PAINT, 0.2)])?;
    let mut actor = fixture.squares(2, 1., &[([200, 200, 200, 255], 0.)])?;
    let mut stream = InstanceBuffer::new(&fixture.device, 1)?;
    let back = fixture.pixel(&view, &[&wall], None, unlit())?;
    let grey = fixture.pixel(&view, &[&actor], None, unlit())?;
    actor.set_opacity(0.5, [0.; 3]);
    // A stream with the atlas frames of a tree draws the item the same way.
    for billboards in [false, true] {
        if billboards {
            stream.enable_billboards(&fixture.device)?;
        }
        let draw = |z: f32, opacity: f32, meshes: &[&GpuMesh]| {
            let objects = SceneInstances {
                buffer: &stream,
                transforms: &[Instance::new([0., 0., z], 1., 0.)],
                batches: &[InstanceBatch {
                    mesh: &item,
                    instances: 0..1,
                    opacity,
                }],
                individual_draws: false,
            };
            fixture.pixel(&view, meshes, Some(objects), unlit())
        };
        let solid = draw(0.5, 1., &[&wall])?;
        assert!(solid[0] > solid[GREEN] + 0.3, "{solid:?}");
        assert_close(draw(0.5, 0.25, &[&wall])?, mix(back, solid, 0.25));
        let behind = mix(mix(back, solid, 0.25), grey, 0.5);
        assert_close(draw(-0.5, 0.25, &[&wall, &actor])?, behind);
        let before = mix(mix(back, grey, 0.5), solid, 0.25);
        assert_close(draw(0.5, 0.25, &[&wall, &actor])?, before);
    }
    Ok(())
}
