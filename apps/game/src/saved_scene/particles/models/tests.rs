use super::*;
use crate::saved_scene::{
    finish_gpu_work,
    particles::{projection::Projection, Reader},
    sims::portrait::readback,
};
use oh_render::preview::{
    CameraView, CascadeSettings, ParticlePass, RenderTarget, SceneBatches, SceneLight,
    SceneRenderer,
};
use oh_scriptcore::particle_frame::{ParticleVisitorV4, TimedModelVisitorV1};
use std::{env, path::PathBuf};

#[test]
fn combined_reader_keeps_full_basis_clock_and_only_local_models() -> Result<()> {
    extern "C" fn mixed(
        _: Option<ParticleVisitorV4>,
        visit: Option<TimedModelVisitorV1>,
        ctx: *mut c_void,
    ) -> isize {
        let visit = visit.unwrap();
        let mut p = ParticleModelPacketV1 {
            owner: 4,
            lot_id: 1,
            model_type: types::MODL,
            model_group: 1,
            model_instance: 7,
            transform: [[0., 0., 2., 8.], [0., -2., 0., 3.], [2., 0., 0., 4.]],
            color: [0.25, 0.5, 1., 1.],
            sort_offset: 0.,
            mode_word: 0,
            flags: 0,
            layer: 0,
            format: 0,
            mode: 0xc0,
            mode_byte: 0,
            buffer: 0,
        };
        visit(ctx, &p, 3.25);
        p.lot_id = 2;
        visit(ctx, &p, 4.);
        p.lot_id = 0;
        visit(ctx, &p, 5.);
        p.lot_id = 1;
        p.flags = 0x40;
        visit(ctx, &p, 6.);
        p.flags = 0;
        p.transform = [[0.; 4]; 3];
        visit(ctx, &p, 7.);
        5
    }
    let projection = Projection {
        camera_axes: [[1., 0., 0.], [0., 1., 0.]],
        forward: Vec3::Z,
        local_vector: &|v| Vec3::new(v.z, v.y, -v.x),
        light_at: &|_, _| None,
    };
    let frame = Frame::read(
        Reader::V5(mixed),
        1,
        false,
        projection,
        &|[x, y, z], inside| (!inside).then_some([z - 1., y, 10. - x]),
    )?
    .context("combined frame")?;
    assert_eq!(frame.unsupported, 1);
    assert_eq!(frame.models.len(), 1);
    let m = &frame.models[0];
    assert_eq!(
        m.transform,
        [[2., 0., 0., 3.], [0., -2., 0., 3.], [0., 0., -2., 2.]]
    );
    assert_eq!(m.color, [0.25, 0.5, 1., 1.]);
    assert_eq!(m.seconds, 3.25);
    Ok(())
}

#[test]
#[ignore = "requires the installed Swarm library and a GPU"]
fn installed_beetle_animates_in_the_lot_color_pass() -> Result<()> {
    let root = PathBuf::from(env::var_os("OPENHOOD_GAME_DIR").context("game root")?);
    let vfs = Vfs::new(oh_vfs::GameInstall::discover(&root)?.sources().to_vec())?;
    let parent = oh_assets::swarm::load_particle_effect(&vfs, "beetleLightFree")?
        .context("beetle parent")?;
    let child =
        oh_assets::swarm::load_particle_effect(&vfs, &parent.effect.metaparticles[0].component)?
            .context("beetle")?;
    let emitter = child
        .effect
        .emitters
        .iter()
        .find(|e| e.flags & oh_assets::swarm::MODEL_PARTICLES != 0)
        .context("model emitter")?;
    let key = oh_assets::swarm::particle_model(emitter.draw.primary);
    let [r, g, b] = emitter.color[0];
    let size = emitter
        .size
        .iter()
        .copied()
        .reduce(f32::max)
        .context("beetle size")?;
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let gpu = (&device, &queue);
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let preview = PreviewRenderer::new(&device, &queue);
    let renderer = SceneRenderer::new(
        &device,
        &preview,
        CascadeSettings {
            resolution: 64,
            ..Default::default()
        },
    )?;
    let target = RenderTarget::new(&device, [512; 2]);
    let camera = CameraView::look_at([0.085, 0.135, 0.082], [0., 0.01, 0.01], 1., [0.005, 10.])?;
    let mut pass = ParticlePass::new(&device);
    let mut models = Cache::default();
    finish_gpu_work(&device, validation)?;
    let mut draw = |time: Option<f32>| -> Result<Vec<u8>> {
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mut frame = Frame::default();
        if let Some(seconds) = time {
            frame.models.push(Placed {
                key,
                transform: [[size, 0., 0., 0.], [0., size, 0., 0.], [0., 0., size, 0.]],
                seconds,
                color: [r, g, b, 1.],
            });
        }
        let draws = models.prepare(&vfs, (&device, &queue, &preview), &mut frame)?;
        assert_eq!(frame.unsupported, 0);
        assert_eq!(draws.len(), usize::from(time.is_some()));
        pass.prepare_models(&device, &queue, draws)?;
        renderer.draw_with_particles(
            gpu,
            &preview,
            &target,
            (&camera, 0., None, None),
            &SceneBatches {
                surfaces: &[],
                objects: None,
            },
            (
                SceneLight {
                    shadows: false,
                    ..Default::default()
                },
                Some(&pass),
            ),
        )?;
        finish_gpu_work(&device, validation)?;
        readback(gpu, &target)
    };
    let base = draw(None)?;
    let first = draw(Some(0.))?;
    assert_eq!(first, draw(Some(0.))?);
    let later = draw(Some(1. / 30.))?;
    assert_eq!(base, draw(None)?);
    let changed = |a: &[u8], b: &[u8]| {
        a.chunks_exact(4)
            .zip(b.chunks_exact(4))
            .filter(|(a, b)| a[..3] != b[..3])
            .count()
    };
    let visible = changed(&first, &base);
    let moved = changed(&first, &later);
    eprintln!(
        "{} {visible} visible pixels, {moved} changed over one tick",
        adapter.get_info().name
    );
    assert!(visible > 100 && moved > 10);
    if let Some(dir) = env::var_os("OPENHOOD_TEST_SWARM_OUTPUT").map(PathBuf::from) {
        std::fs::create_dir_all(&dir)?;
        for (name, pixels) in [("beetle", first), ("beetle-next", later)] {
            image::save_buffer(
                dir.join(format!("{name}.png")),
                &pixels,
                512,
                512,
                image::ColorType::Rgba8,
            )?;
        }
    }
    Ok(())
}
