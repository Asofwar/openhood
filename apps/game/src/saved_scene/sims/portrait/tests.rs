use super::*;
use oh_scriptcore::ui_image_frame::UiImageKeyV1;

fn layer() -> UiImageV1 {
    UiImageV1 {
        image: 11,
        world: 7,
        template: 43,
        key: UiImageKeyV1 {
            type_id: 0x0580_a2ce,
            group: 1,
            instance: 99,
        },
        source: UiImageKeyV1 {
            type_id: types::SIMO,
            group: 3,
            instance: 99,
        },
        thumbnail_state: 3,
        extent: [128; 2],
        texture: [128; 2],
        age_gender: 0x2110,
        pose: 1,
        geometry: name_hash("thumbnail"),
        ..Default::default()
    }
}

#[test]
fn request_requires_ready_matching_outfit_and_supported_camera_and_pose() {
    let original = layer();
    let model = ModelId {
        handle: 19,
        guid: 43,
        outfit: Tgi {
            type_id: types::SIMO,
            group: 3,
            instance: 99,
        },
    };
    let request = Request::new(&original, &[model]).unwrap();
    assert_eq!(request.model, model);
    assert_eq!(request.pose, 1);
    assert!(Request::new(&original, &[]).is_none());
    let mut changed = model;
    changed.outfit.group += 1;
    assert!(Request::new(&original, &[changed]).is_none());
    for bad in [
        UiImageV1 {
            template: 44,
            ..original
        },
        UiImageV1 {
            thumbnail_state: 2,
            ..original
        },
        UiImageV1 {
            technique: 3,
            ..original
        },
        UiImageV1 {
            camera: 3,
            ..original
        },
        UiImageV1 {
            extent: [0, 8],
            ..original
        },
        UiImageV1 {
            pose: 32,
            ..original
        },
        UiImageV1 {
            age_gender: 0x2820,
            ..original
        },
    ] {
        assert!(Request::new(&bad, &[model]).is_none());
    }
}

#[test]
fn an_index_past_the_moods_names_the_ghost_of_a_death() {
    for (index, expected) in [
        (0, None),
        (5, None),
        (6, Some(1)),
        (31, Some(26)),
        (32, None),
        (-4, None),
    ] {
        assert_eq!(ghost(index), expected, "index {index}");
    }
}

#[test]
fn a_ghost_takes_the_calm_pose_of_its_age_and_species() {
    for (flags, expected) in [
        (0x2110, "a_simbin_simPose_neural01"),
        (0x2102, "p_simbin_simPose_01_smile01_x"),
        (0x2101, "b_solo_thumbnailPose_standing_x"),
        (0x1520, "al_simbin_simPose_neutral01"),
        (0x1720, "ar_petNeeds_facePose_neutral_x"),
    ] {
        let expected = abi::clip_instance_from_name(expected).unwrap();
        let taken = clip(flags, 6, |_| true).unwrap();
        assert_eq!(taken.instance, expected, "{flags:#x}");
    }
}

#[test]
fn mood_uses_clip_age_prefix_and_standing_only_when_necessary() {
    let present = |_: &Tgi| true;
    let happy = clip(0x2110, 1, present).unwrap();
    assert_eq!(
        happy.instance,
        abi::clip_instance_from_name("a_portraitPose_happy_x").unwrap()
    );
    assert_ne!(happy, clip(0x2104, 1, present).unwrap());
    assert_ne!(happy, clip(0x2110, 0, present).unwrap());
    let standing = clip(0x2110, 1, |key| *key != happy).unwrap();
    assert_eq!(
        standing.instance,
        abi::clip_instance_from_name("a_solo_thumbnailPose_standing_x").unwrap()
    );
    assert!(clip(0x2110, 1, |_| false).is_err());
}

#[test]
fn camera_frames_the_jaw_from_installed_view_and_scale() -> Result<()> {
    let ini = b"[Other]\nView = (1,1,1)\n[DefaultSimHead]\nPositionFromScale = True\nView = (0, 0, -3)\nUp = (0, 1, 0)\nFOV = 60 ; degrees\nType = Perspective\nScaleModifier = 2\n[Next]\nFOV = 0";
    let view = camera(ini, "DefaultSimHead", Vec3::new(1., 2., 3.), [128; 2])?;
    assert_eq!(view.target(), [1., 2., 3.]);
    let expected = 3. + 0.15 * 3f32.sqrt() * 4.;
    assert!((view.eye()[2] - expected).abs() < 1e-5);
    assert!(camera(ini, "Unknown", Vec3::ZERO, [128; 2]).is_err());
    Ok(())
}

#[test]
fn pet_camera_and_clip_resolve_the_species_and_expansion() -> Result<()> {
    let (key, section) = camera_section(0x1520, 0);
    assert_eq!(section, "LittleDogAdultHead");
    assert_eq!(key.group, PETS);
    let ini = b"[LittleDogAdultHead]\nPositionFromScale = true\nView = (0,0,-1)\nPosition = (1,2,3)\nFOV = 60";
    assert_eq!(
        camera(ini, &section, Vec3::Y, [64; 2])?.target(),
        [1., 3., 3.]
    );
    assert_eq!(camera_section(0x1520, 1).1, "LittleDogAdultHeadBust");
    let happy = clip(0x1520, 1, |_| true)?;
    assert_eq!(happy.group, PETS);
    assert_eq!(
        happy.instance,
        abi::clip_instance_from_name("al_petNeeds_facePose_happy_x").unwrap()
    );
    Ok(())
}

#[test]
#[ignore = "requires a local offscreen wgpu adapter"]
fn independent_pose_draws_transparent_rgba_without_moving_the_actor() -> Result<()> {
    use oh_formats::rcol::{Mesh, MeshPart};
    use oh_render::preview::{prepare_mesh, Influence};
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let renderer = PreviewRenderer::new(&device, &queue);
    let pipeline = SkinningPipeline::new(&device)?;
    let prepared = prepare_mesh(&Mesh {
        positions: vec![[-0.6, -0.5, 0.], [0.6, -0.5, 0.], [0., 0.6, 0.]],
        normals: vec![[0., 0., 1.]; 3],
        uvs: vec![[0.; 2]; 3],
        indices: vec![0, 1, 2],
        parts: vec![MeshPart {
            name: 0,
            indices: 0..3,
            flags: 0,
            materials: vec![],
            textures: vec![],
        }],
        ..Default::default()
    })?;
    let materials = renderer.bind_images(std::iter::empty());
    let influence = Influence::new([0; 4], [1., 0., 0., 0.], 1)?;
    let (mesh, actor) = pipeline.upload(
        &device,
        &renderer,
        &prepared,
        (&materials, &[None]),
        &[influence; 3],
        1,
    )?;
    let portrait = pipeline.separate_pose(&device, &actor);
    pipeline.dispatch(
        &device,
        &queue,
        &actor,
        &[Mat4::from_translation(Vec3::X * 20.)],
    )?;
    pipeline.dispatch(&device, &queue, &portrait, &[Mat4::IDENTITY])?;
    let camera = CameraView::look_at([0., 0., 2.], [0.; 3], 1., [0.1, 10.])?;
    let target = RenderTarget::new(&device, [33; 2]);
    for (pose, alpha) in [(&portrait, 255), (&actor, 0)] {
        renderer.draw_portrait(&device, &queue, &target, &mesh, pose, &camera)?;
        let rgba = readback((&device, &queue), &target)?;
        assert_eq!(rgba.len(), 33 * 33 * 4);
        assert_eq!(rgba[(16 * 33 + 16) * 4 + 3], alpha);
        assert_eq!(rgba[3], 0);
    }
    assert!(pollster::block_on(validation.pop()).is_none());
    Ok(())
}
