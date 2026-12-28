//! The sun, the moon, the stars and the clouds in the sky over a lot.
use anyhow::Result;
use glam::Vec3;
use oh_render::preview::{
    wgpu, CameraView, CascadeSettings, GammaCurve, PixelLayout, PreparedCube, PreparedTexture,
    PreviewRenderer, RenderTarget, SceneBatches, SceneLight, SceneRenderer, SkyBodies, SkyClouds,
    SkyGradient, SkyMaterialSource,
};
use std::f32::consts::FRAC_PI_2;

const SIDE: u32 = 33;
const WHITE: [u8; 4] = [255; 4];
const BLACK: [u8; 4] = [0, 0, 0, 255];
const SKY: f32 = 0.1;

fn image(width: u32, texels: &[[u8; 4]]) -> Vec<PreparedTexture> {
    vec![PreparedTexture {
        size: [width, texels.len() as u32 / width],
        row_pitch: width * 4,
        layout: PixelLayout::Rgba8,
        data: texels.concat(),
    }]
}

struct Stage {
    device: wgpu::Device,
    queue: wgpu::Queue,
    preview: PreviewRenderer,
    renderer: SceneRenderer,
}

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

    /// Stars only on the lower face, the third phase green and the others red,
    /// a halo that is even, and clouds in the right half of their noise.
    fn material(&self) -> Result<()> {
        let faces = [BLACK, BLACK, BLACK, WHITE, BLACK, BLACK];
        let star_noise = PreparedCube {
            // Large enough that the next face does not bleed into the middle.
            faces: faces.map(|face| image(8, &[face; 64])),
        };
        let white = image(1, &[WHITE]);
        let normals = image(1, &[[128, 128, 255, 255]]);
        let (red, green) = (image(1, &[[255, 0, 0, 255]]), image(1, &[[0, 255, 0, 255]]));
        let clouds = image(2, &[BLACK, WHITE]);
        // Round the disc the picture is clear, and the normals face the viewer.
        let clear = image(1, &[[0; 4]]);
        let mut moons = [red.as_slice(); 8];
        moons[2] = &green;
        moons[3] = &clear;
        self.renderer.upload_sky_material(
            (&self.device, &self.queue),
            &SkyMaterialSource {
                star_noise: &star_noise,
                star_field: &white,
                moons,
                moon_normals: &normals,
                sun_halo: &white,
                moon_halo: &white,
                clouds: &clouds,
            },
        )
    }

    /// The middle of a picture taken towards a direction of the world.
    fn towards(&self, direction: Vec3, sky: SkyGradient, bloom: bool) -> Result<[u8; 3]> {
        let (device, queue) = (&self.device, &self.queue);
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        // The lot stands far from the middle of the world and is turned.
        let eye = Vec3::new(3., 20., -5.);
        let yaw = sky.world_dome().map_or(0., |(_, yaw)| yaw);
        let look = glam::Quat::from_rotation_y(-yaw) * direction;
        let mut view = CameraView::look_at(eye.into(), (eye + look).into(), 1., [0.1, 3000.])?
            .with_sky_gradient(sky);
        if bloom {
            // So large a coefficient leaves the values as they are.
            view = view
                .with_bloom(false)
                .with_gamma_curve(GammaCurve::new([1e6; 3])?);
        }
        let target = RenderTarget::new(device, [SIDE; 2]);
        self.renderer.draw(
            (device, queue),
            &self.preview,
            &target,
            &view,
            &SceneBatches::default(),
            SceneLight {
                shadows: false,
                toward_light: [0., 1., 0.],
                ..Default::default()
            },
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
        let at = (SIDE / 2 * pitch + SIDE / 2 * 4) as usize;
        Ok([bytes[at], bytes[at + 1], bytes[at + 2]])
    }
}

/// An even sky with a sun in the south-east, over a lot that is turned.
fn sky(bodies: SkyBodies) -> Result<SkyGradient> {
    let yaw = 0.7;
    let sun = glam::Quat::from_rotation_y(-yaw) * toward_sun();
    SkyGradient::new([[SKY; 3]; 4], sun.into())?
        .with_world_dome([900., 40., -300.], yaw)?
        .with_bodies(bodies)
}

fn toward_sun() -> Vec3 {
    Vec3::new(0.5, 0.6, 0.3).normalize()
}

fn assert_color(name: &str, found: [u8; 3], expected: [f32; 3]) {
    let expected = expected.map(|channel| (channel.min(1.) * 255.).round() as u8);
    let close = (0..3).all(|i| found[i].abs_diff(expected[i]) <= 2);
    assert!(close, "{name}: {found:?} is not {expected:?}");
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn the_sun_and_the_moon_stand_opposite_each_other() -> Result<()> {
    let stage = Stage::new()?;
    let sun = SkyBodies {
        sizes: [0.05, 0., 0.05, 0.],
        sun: [0.6, 0.3, 0.],
        halo: [0., 0., 0.5],
        phase: 2,
        moon: 1.,
        ..Default::default()
    };
    let look = |towards, bodies| stage.towards(towards, sky(bodies)?, false);
    // Without its pictures the sky stays as it was.
    assert_color("plain", look(toward_sun(), sun)?, [SKY; 3]);
    stage.material()?;
    assert_color("sun", look(toward_sun(), sun)?, [0.7, 0.4, 0.1]);
    let beside = Vec3::new(0.3, 0.6, 0.5).normalize();
    assert_color("beside the sun", look(beside, sun)?, [SKY; 3]);
    let glowing = SkyBodies {
        sizes: [0.05, 0.4, 0.05, 0.4],
        ..sun
    };
    assert_color("halo", look(beside, glowing)?, [0.1, 0.1, 0.6]);
    assert_color("moon", look(-toward_sun(), sun)?, [0., 1., 0.]);
    let clear = SkyBodies { phase: 3, ..sun };
    assert_color("round the moon", look(-toward_sun(), clear)?, [SKY; 3]);
    let pale = SkyBodies { moon: 0.5, ..sun };
    assert_color("pale moon", look(-toward_sun(), pale)?, [0.05, 0.55, 0.05]);
    let full = SkyBodies { phase: 0, ..sun };
    assert_color("full moon", look(-toward_sun(), full)?, [1., 0., 0.]);
    assert_color("moon halo", look(-beside, glowing)?, [0.3, 0.35, 0.43]);
    let gone = SkyBodies {
        sizes: [0.; 4],
        ..sun
    };
    assert_color("no sun", look(toward_sun(), gone)?, [SKY; 3]);
    assert_color("no moon", look(-toward_sun(), gone)?, [SKY; 3]);
    // The sea hides what is below it.
    let sunk = sky(sun)?.with_minimum_y(0.)?;
    let clear = stage.towards(-toward_sun(), sunk, false)?;
    assert_color("below the sea", clear, [0.09, 0.11, 0.14]);
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn the_stars_turn_with_the_dome_and_show_where_it_is_dark() -> Result<()> {
    let stage = Stage::new()?;
    stage.material()?;
    let look = |towards, bodies| stage.towards(towards, sky(bodies)?, false);
    let night = SkyBodies {
        stars: 1.,
        ..Default::default()
    };
    // Seen from a place far from the middle of the world.
    assert_color("stars", look(Vec3::NEG_Y, night)?, [0.8; 3]);
    assert_color("no stars", look(Vec3::Y, night)?, [SKY; 3]);
    let dusk = SkyBodies {
        stars: 0.5,
        ..night
    };
    assert_color("dusk", look(Vec3::NEG_Y, dusk)?, [0.3; 3]);
    let day = SkyBodies { stars: 0., ..night };
    assert_color("day", look(Vec3::NEG_Y, day)?, [SKY; 3]);
    // A quarter turn round X brings the lower face to the south.
    let turned = SkyBodies {
        turn: [0., FRAC_PI_2],
        ..night
    };
    assert_color("turned", look(Vec3::Z, turned)?, [0.8; 3]);
    assert_color("turned away", look(Vec3::NEG_Y, turned)?, [SKY; 3]);
    // Round Z first.
    let twice = SkyBodies {
        turn: [FRAC_PI_2; 2],
        ..night
    };
    assert_color("turned twice", look(Vec3::Z, twice)?, [0.8; 3]);
    let once = SkyBodies {
        turn: [FRAC_PI_2, 0.],
        ..night
    };
    assert_color("turned round Z", look(Vec3::NEG_X, once)?, [0.8; 3]);
    Ok(())
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn the_clouds_lie_in_two_layers_that_drift() -> Result<()> {
    let stage = Stage::new()?;
    stage.material()?;
    let layer = |offset, color: [f32; 3], shadow| SkyClouds {
        offset: [offset, 0.],
        threshold: 0.5,
        sharpness: 0.5,
        tints: [color, color, [0., 0., 1.], [0., 0., 1.], shadow],
    };
    let clouds = |lower, upper| SkyBodies {
        clouds: Some([
            layer(lower, [0., 1., 0.], [0.; 3]),
            layer(upper, [1., 0., 0.], [0., 0., 1.]),
        ]),
        ..Default::default()
    };
    let look = |towards, bodies| stage.towards(towards, sky(bodies)?, false);
    // Overhead the noise is that of the offset.
    assert_color("clear", look(Vec3::Y, clouds(0.25, 0.25))?, [SKY; 3]);
    assert_color("lower", look(Vec3::Y, clouds(0.75, 0.25))?, [0., 1., 0.]);
    // The upper ones are over them and have a shadow.
    assert_color(
        "upper",
        look(Vec3::Y, clouds(0.75, 0.75))?,
        [0.65, 0., 0.35],
    );
    // Colours brighter than one are cut before the layers are mixed, the shadow
    // is not: half of the upper layer lies over the lower one.
    let mut bright = clouds(0.75, 0.75);
    if let Some([lower, upper]) = &mut bright.clouds {
        lower.tints = [[0., 1.5, 0.4]; 5];
        *upper = SkyClouds {
            threshold: 1. - 1. / 255.,
            tints: [
                [1.5, 0., 0.4],
                [1.5, 0., 0.4],
                [0.; 3],
                [0.; 3],
                [2., 0., 0.4],
            ],
            ..*upper
        };
    }
    let shadow = 0.35 * 0.25;
    assert_color(
        "bright",
        look(Vec3::Y, bright)?,
        [0.5 * (1. + shadow), 0.5, 0.4],
    );
    // They thin out towards the horizon and go nowhere below it.
    assert_color("horizon", look(Vec3::X, clouds(0.75, 0.75))?, [SKY; 3]);
    assert_color("ground", look(Vec3::NEG_Y, clouds(0.75, 0.75))?, [SKY; 3]);
    // Thick clouds keep the sky from blooming.
    let grey = |offset| -> Result<_> {
        let mut bodies = clouds(offset, 0.25);
        if let Some(layers) = &mut bodies.clouds {
            layers
                .iter_mut()
                .for_each(|layer| layer.tints = [[0.5; 3]; 5]);
        }
        let sky = SkyGradient::new([[0.5; 3]; 4], [0., 1., 0.])?
            .with_world_dome([0.; 3], 0.)?
            .with_bloom_weight(1.)?;
        stage.towards(Vec3::Y, sky.with_bodies(bodies)?, true)
    };
    let [open, covered] = [grey(0.25)?, grey(0.75)?];
    assert!(open[0] > covered[0] + 5, "{open:?} {covered:?}");
    Ok(())
}
