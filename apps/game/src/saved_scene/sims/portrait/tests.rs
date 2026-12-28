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

/// A table of part views with one row, a quarter turn to the left side.
fn part_views(row: &str) -> Vec<u8> {
    let mut table = Vec::new();
    for word in [3u32, 1, 0, 0, 1] {
        table.extend(word.to_le_bytes());
    }
    // The key of the chunk, its place and size, then the version and the count.
    for word in [
        0x1dcc_3c9e,
        0,
        types::BONE_DELTA,
        1,
        44,
        52,
        1,
        1,
        name_hash(row),
    ] {
        table.extend(u32::to_le_bytes(word));
    }
    let quarter = std::f32::consts::FRAC_1_SQRT_2;
    for value in [4., 1., 0., 1., 1., 1., 0., quarter, 0., quarter] {
        table.extend(f32::to_le_bytes(value));
    }
    table
}

/// The camera files, the one of the later pack first.
const CAMERA_FILES: [&str; 2] = [
    "[HorseAdultSideView]\nPositionFromScale = false\nView = (2,0,0)\nPosition = (-3,1,0)\nFOV = 22\n\
     [HorseChildSideView]\nPositionFromScale = false\nView = (1,0,0)\nPosition = (-2,1,0)\nFOV = 15\n\
     [thumbnail_uuTop]\nPositionFromScale = false\nView = (0,0,-1)\nPosition = (0,2,2)",
    "[DefaultCASPart]\nPositionFromScale = true\nView = (0,0,-1)\nFOV = 20\n\
     [DefaultSimBody]\nPositionFromScale = false\nPosition = (0,0.95,10)\nView = (0,0,-1)\nFOV = 12\n\
     [thumbnail_uuTop]\nPositionFromScale = false\nView = (0,0,-1)\nPosition = (0,7,7)",
];

fn assert_near(point: [f32; 3], expected: [f32; 3]) {
    let distance = (Vec3::from(point) - Vec3::from(expected)).length();
    assert!(distance < 1e-3, "{point:?} is not {expected:?}");
}

#[test]
fn whole_bodies_have_the_cameras_of_their_species() -> Result<()> {
    let views = part_views("thumbnail_adAll");
    let eye = |flags, camera| -> Result<([f32; 3], [f32; 3])> {
        let lens = whole_lens(flags, camera, &CAMERA_FILES, &views)?;
        let view = lens.view(Vec3::Y, 1., [256; 2])?;
        Ok((view.eye(), view.target()))
    };
    // A person stands before a camera of its own.
    assert_eq!(eye(0x2110, 2)?, ([0., 0.95, 10.], [0., 0.95, 9.]));
    // A quarter turn puts the camera of an adult dog on its left side.
    let (dog, target) = eye(0x1420, 2)?;
    assert_eq!(dog, [4., 1., 0.]);
    assert_near(target, [3., 1., 0.]);
    // Without a row of its own the animal is fitted into the picture.
    let (puppy, target) = eye(0x1404, 2)?;
    assert_eq!(target, [0., 1., 0.]);
    assert_near(puppy, [0., 1., 1. / 10f32.to_radians().sin()]);
    // The side view belongs to horses.
    assert_eq!(eye(0x1220, 3)?.0, [-3., 1., 0.]);
    assert_eq!(eye(0x1204, 3)?.0, [-2., 1., 0.]);
    assert!(eye(0x2110, 3).is_err());
    assert!(eye(0x1420, 3).is_err());
    Ok(())
}

#[test]
fn a_part_stands_before_the_camera_with_the_most_exact_name() -> Result<()> {
    let eye = |row: &str, flags, part| -> Result<[f32; 3]> {
        let lens = part_lens(&CAMERA_FILES, &part_views(row), &part_keys(flags, part))?;
        Ok(lens.view(Vec3::Y, 1., [256; 2])?.eye())
    };
    let (table, fitted) = ([4., 1., 0.], [0., 1., 1. / 10f32.to_radians().sin()]);
    // The woman of 0x2110 finds a row for women and one for both genders, a
    // part for both genders finds the row for men.
    assert_near(eye("thumbnail_afHair", 0x2110, "Hair")?, table);
    assert_near(eye("thumbnail_auHair", 0x2110, "Hair")?, table);
    assert_near(eye("thumbnail_uuHair", 0x2110, "Hair")?, table);
    assert_near(eye("thumbnail_amHair", 0x3110, "Hair")?, table);
    assert_near(eye("thumbnail_amHair", 0x2110, "Hair")?, fitted);
    assert_near(eye("thumbnail_tuHair", 0x2110, "Hair")?, fitted);
    assert_near(eye("thumbnail_tuHair", 0x1008, "Hair")?, table);
    assert_near(eye("thumbnail_acHead", 0x1320, "Head")?, table);
    // A section with the name is enough, and the latest pack brings it.
    assert_near(eye("thumbnail_auHair", 0x2110, "Top")?, [0., 2., 2.]);
    assert_near(eye("thumbnail_auTop", 0x2110, "Top")?, table);
    Ok(())
}

#[test]
fn a_placed_camera_sees_all_that_lies_between_its_limits() -> Result<()> {
    let depths = |fit| -> Result<[f32; 2]> {
        let ini = format!("[A]\nPositionFromScale = {fit}");
        let lens = lens(ini.as_bytes(), name_hash("A"))?.context("no section")?;
        Ok(lens.depths(1.5, 0.5))
    };
    // A fitted camera keeps to the part, a placed one also shows the body
    // that stands closer than the part does.
    assert_eq!(depths(true)?, [0.99, 2.02]);
    assert_eq!(depths(false)?, [0.1, 1000.]);
    Ok(())
}

#[test]
fn a_section_without_a_field_of_view_has_the_one_of_the_game() -> Result<()> {
    let fov = |line| -> Result<f32> {
        let ini = format!("[A]\nView = (0,0,-1)\n{line}");
        Ok(lens(ini.as_bytes(), name_hash("A"))?
            .context("no section")?
            .fov)
    };
    assert_eq!(fov("")?, 12f32.to_radians());
    assert_eq!(fov("FOV = 0")?, 25f32.to_radians());
    assert_eq!(fov("FOV = 40")?, 40f32.to_radians());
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
