use super::*;
use abi::{NeedSimModelV1, SimArrayV1, SimSinkV2};

extern "system" fn source(
    lot: u64,
    need: Option<NeedSimModelV1>,
    sink: Option<SimSinkV2>,
    ctx: *mut c_void,
) -> i32 {
    let (Some(need), Some(sink)) = (need, sink) else {
        return -1;
    };
    let mut actor = SimActorV2 {
        guid: 0x1_0000_0009,
        handle: 17,
        level: if lot == 6 { 2 } else { -1 },
        world: [[0.; 3]; 4],
        samples: SimArrayV1 {
            data: std::ptr::null(),
            len: 0,
        },
        status: abi::BUILDING,
        model: std::ptr::null(),
    };
    if need(ctx, actor.guid, actor.handle) != 1 {
        return -1;
    }
    sink(ctx, &actor);
    actor.guid = 0x2_0000_0009;
    actor.handle = 18;
    actor.status = abi::FAILED;
    if lot == 7 {
        actor.level = 0;
    }
    sink(ctx, &actor);
    actor.guid = 0x3_0000_0009;
    actor.handle = 19;
    actor.status = match lot {
        1 | 2 | 6 | 7 => abi::UNPLACED,
        3 | 4 => abi::READY,
        _ => u32::MAX,
    };
    if lot == 4 {
        actor.samples.len = 1;
    }
    sink(ctx, &actor);
    if lot == 2 {
        4
    } else {
        3
    }
}

#[test]
fn reports_unready_nodes_and_rejects_incomplete_or_invalid_frames() -> Result<()> {
    let source = Source::V2(source);
    let active = |_, _| false;
    let rooted = |level: i32, _: [f32; 3]| (0..=2).contains(&level);
    let (ready, stats) = read_frame(source, 1, &active, &rooted)?;
    assert!(
        !stats.detail_pending,
        "basement is outside the scanned floors"
    );
    let (_, above) = read_frame(source, 6, &active, &rooted)?;
    assert!(
        above.detail_pending,
        "a building Sim under a floor root blocks"
    );
    let (_, failed) = read_frame(source, 7, &active, &rooted)?;
    assert_eq!(failed.failed, 1);
    assert!(
        !failed.detail_pending,
        "failed assembly has no active request"
    );
    assert!(ready.is_empty());
    assert_eq!(
        (stats.placed, stats.building, stats.failed, stats.unplaced),
        (3, 1, 1, 1)
    );
    for lot in [2, 4, 5] {
        assert!(read_frame(source, lot, &active, &rooted).is_err());
    }
    // One Sim without its model is a matter of that Sim.
    let (bare, _) = read_frame(source, 3, &active, &rooted)?;
    assert!(bare[&19].model.is_none());
    Ok(())
}

fn held_sample() -> SimSampleV1 {
    SimSampleV1 {
        clip_instance: 9,
        seconds: 0.5,
        weight: 1.,
        ..Default::default()
    }
}

fn held_actor(samples: &[SimSampleV1]) -> SimActorV2 {
    SimActorV2 {
        guid: 12,
        handle: 4,
        level: 1,
        world: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.], [3., 4., 5.]],
        status: abi::READY,
        samples: samples.into(),
        model: std::ptr::null(),
    }
}

extern "system" fn live_source(
    frame: u64,
    need: Option<NeedSimModelV1>,
    sink: Option<abi::SimSinkV3>,
    ctx: *mut c_void,
) -> i32 {
    let (Some(need), Some(sink)) = (need, sink) else {
        return -1;
    };
    if need(ctx, 12, 4) != 0 {
        return -1;
    }
    let mut rotation = JointRotationV1 {
        index: 0,
        rotation: [0., 1., 0., 0.],
    };
    match frame {
        2 => rotation.rotation = [0., 0., 1., 0.],
        3 => rotation.rotation[0] = f32::NAN,
        4 => rotation.index = 1,
        5 => {
            sink(ctx, std::ptr::null());
            return 1;
        }
        _ => (),
    }
    let changes = [rotation];
    let samples = [held_sample()];
    let mut actor = SimActorV3 {
        base: held_actor(&samples),
        rotations: changes.as_slice().into(),
    };
    if frame == 6 {
        actor.rotations.data = std::ptr::null();
    }
    if frame == 7 {
        actor.rotations.len = 0;
    }
    sink(ctx, &actor);
    1
}

fn held_clip(scratch: &std::path::Path) -> Result<Vfs> {
    held_clip_in(scratch, 0)
}

fn held_clip_in(scratch: &std::path::Path, group: u32) -> Result<Vfs> {
    // One held CLIP translation moves the root one unit on X in both frames.
    let mut clip = vec![0; 40];
    clip.extend(b"_S3Clip_");
    for word in [2u32, 0, 1f32.to_bits(), 2, 1, 0, 56, 76, 48, 53] {
        clip.extend(word.to_le_bytes());
    }
    clip.extend(b"hold\0\0\0\0");
    for word in [76u32, 23, 0, 1f32.to_bits(), 0x0112_0001, 0, 1023] {
        clip.extend(word.to_le_bytes());
    }
    let size = (clip.len() - 40) as u32;
    clip[8..12].copy_from_slice(&size.to_le_bytes());
    clip[12..16].copy_from_slice(&28u32.to_le_bytes());
    let key = Tgi {
        type_id: oh_formats::types::CLIP,
        group,
        instance: 9,
    };
    let mut writer = oh_dbpf::PackageWriter::new();
    writer.add(key, &clip, false)?;
    std::fs::create_dir_all(scratch)?;
    let package = scratch.join("held.package");
    std::fs::write(&package, writer.finish()?)?;
    Vfs::with_cache(
        vec![oh_vfs::Source::new(package, 0)],
        &scratch.join("index"),
    )
}

fn read_cached(source: Source, frame: u64) -> Result<PoseSignature> {
    let (mut inputs, stats) =
        read_frame(source, frame, &|id, guid| id == 4 && guid == 12, &|_, _| {
            true
        })?;
    assert_eq!(stats.placed, 1);
    let input = inputs.remove(&4).context("missing cached Sim frame")?;
    assert!(input.model.is_none());
    Ok(input.pose)
}

fn root_rig() -> Result<pose::Rig> {
    Ok(pose::Rig::new(oh_anim::Skeleton::from_json(
        br#"{"version":1,"joints":[{"id":23,"name":"root"}]}"#,
    )?))
}

#[test]
fn cached_live_actor_reposes_when_only_its_joint_rotation_changes() -> Result<()> {
    let scratch = tempfile::tempdir()?;
    let vfs = held_clip(scratch.path())?;
    let mut rig = root_rig()?;
    let read = |frame| read_cached(Source::V3(live_source), frame);
    let placement = Mat4::from_translation(Vec3::new(3., 4., 5.));
    let mut palette = |signature: &PoseSignature| {
        rig.palette(
            &vfs,
            &signature.samples,
            &signature.rotations,
            &signature.translations,
            &[],
            placement,
        )
    };
    let first = read(1)?;
    assert_eq!(first, read(1)?);
    let second = read(2)?;
    assert_eq!(first.samples, second.samples);
    assert_eq!(first.samples[0].clip_instance, held_sample().clip_instance);
    assert_ne!(first, second);
    let a = palette(&first)?;
    let b = palette(&second)?;
    assert_eq!(a[0].transform_vector3(Vec3::Y), Vec3::Y);
    assert_eq!(b[0].transform_vector3(Vec3::Y), -Vec3::Y);
    assert_eq!(b[1], placement);
    for frame in [3, 4] {
        assert!(palette(&read(frame)?).is_err());
    }
    for frame in [5, 6] {
        assert!(read(frame).is_err());
    }
    let reset = read(7)?;
    assert_ne!(second, reset);
    let translated = placement * Mat4::from_translation(Vec3::X);
    assert_eq!(a[0].w_axis, translated.w_axis);
    assert_eq!(b[0].w_axis, translated.w_axis);
    assert_eq!(palette(&reset)?, [translated, placement]);
    Ok(())
}

/// The scripts keep the key they asked for, so a sample names group 0 even
/// when the clip was found, and lies, under the paired group.
#[test]
fn a_sample_poses_from_a_clip_kept_only_under_the_paired_group() -> Result<()> {
    let scratch = tempfile::tempdir()?;
    let vfs = held_clip_in(scratch.path(), 0x0800_0000)?;
    let sample = held_sample();
    assert_eq!(sample.clip_group, 0);
    let placement = Mat4::from_translation(Vec3::new(3., 4., 5.));
    let palette = root_rig()?.palette(&vfs, &[sample], &[], &[], &[], placement)?;
    assert_eq!(
        palette,
        [placement * Mat4::from_translation(Vec3::X), placement]
    );
    // A clip no package has under either key still rejects the pose.
    let other = held_clip_in(&scratch.path().join("other"), 0x0200_0000)?;
    assert!(root_rig()?
        .palette(&other, &[sample], &[], &[], &[], placement)
        .is_err());
    Ok(())
}

extern "system" fn held_source(
    _: u64,
    _: Option<NeedSimModelV1>,
    sink: Option<SimSinkV2>,
    ctx: *mut c_void,
) -> i32 {
    let Some(sink) = sink else { return -1 };
    let samples = [held_sample()];
    sink(ctx, &held_actor(&samples));
    1
}

extern "system" fn complete_source(
    frame: u64,
    need: Option<NeedSimModelV1>,
    sink: Option<abi::SimSinkV4>,
    ctx: *mut c_void,
) -> i32 {
    let (Some(need), Some(sink)) = (need, sink) else {
        return -1;
    };
    if need(ctx, 12, 4) != 0 {
        return -1;
    }
    let samples = [held_sample()];
    let rotations = [JointRotationV1 {
        index: 0,
        rotation: [0., 1., 0., 0.],
    }];
    let translations = [JointTranslationV1 {
        index: 0,
        translation: [if frame == 2 { 8. } else { 2. }, 3., 4.],
    }];
    let mut actor = SimActorV4 {
        base: SimActorV3 {
            base: held_actor(&samples),
            rotations: rotations.as_slice().into(),
        },
        translations: translations.as_slice().into(),
    };
    match frame {
        3 => actor.translations.len = 0,
        4 => actor.base.rotations.len = 0,
        5 => {
            actor.base.rotations.len = 0;
            actor.translations.len = 0;
        }
        6 => {
            sink(ctx, std::ptr::null());
            return 1;
        }
        7 => actor.translations.len = usize::MAX,
        8 => {
            sink(ctx, &actor);
            actor.base.base.guid = 13;
            actor.base.base.handle = 5;
            actor.translations.data = std::ptr::null();
            sink(ctx, &actor);
            return 2;
        }
        _ => (),
    }
    sink(ctx, &actor);
    1
}

#[test]
fn v4_reposes_a_cached_model_when_only_the_final_joint_position_changes() -> Result<()> {
    let scratch = tempfile::tempdir()?;
    let vfs = held_clip(scratch.path())?;
    let mut rig = root_rig()?;
    let placement = Mat4::from_translation(Vec3::new(3., 4., 5.));
    let read = |frame| read_cached(Source::V4(complete_source), frame);
    let mut palette = |s: &PoseSignature| {
        rig.palette(
            &vfs,
            &s.samples,
            &s.rotations,
            &s.translations,
            &s.ik_targets,
            placement,
        )
    };
    let first = read(1)?;
    let second = read(2)?;
    assert_eq!(first, read(1)?);
    assert_eq!(first.samples, [held_sample()]);
    assert_eq!(first.samples, second.samples);
    assert_eq!(first.rotations, second.rotations);
    assert_ne!(first, second);
    let a = palette(&first)?;
    let b = palette(&second)?;
    assert_eq!(a[0].w_axis.truncate(), Vec3::new(5., 7., 9.));
    assert_eq!(b[0].w_axis.truncate(), Vec3::new(11., 7., 9.));
    assert_eq!(b[0].transform_vector3(Vec3::X), -Vec3::X);
    assert_eq!(b[1], placement);
    let position_only = read(4)?;
    assert!(position_only.rotations.is_empty());
    assert_eq!(
        palette(&position_only)?[0],
        Mat4::from_translation(Vec3::new(5., 7., 9.))
    );
    let v3 = read_cached(Source::V3(live_source), 1)?;
    assert_eq!(read(3)?, v3);
    let v2 = read_cached(Source::V2(held_source), 1)?;
    assert_eq!(read(5)?, v2);
    assert_eq!(
        palette(&v2)?[0],
        placement * Mat4::from_translation(Vec3::X)
    );
    Ok(())
}

#[test]
fn invalid_v4_records_discard_even_previously_collected_actors() -> Result<()> {
    for frame in 6..=8 {
        let result = read_frame(Source::V4(complete_source), frame, &|_, _| true, &|_, _| {
            true
        });
        let error = result.err().context("incomplete V4 frame accepted")?;
        if frame == 8 {
            assert!(format!("{error:#}").contains("invalid array"));
        }
    }
    Ok(())
}

extern "system" fn faded_source(
    frame: u64,
    need: Option<NeedSimModelV1>,
    sink: Option<abi::SimSinkV5>,
    ctx: *mut c_void,
) -> i32 {
    let (Some(need), Some(sink)) = (need, sink) else {
        return -1;
    };
    let mut actor = SimActorV5 {
        base: SimActorV4 {
            base: SimActorV3 {
                base: held_actor(&[]),
                rotations: [].as_slice().into(),
            },
            translations: [].as_slice().into(),
        },
        opacity: match frame {
            1 => 0.5,
            4 => f32::NAN,
            _ => 0.,
        },
    };
    if frame == 3 {
        actor.base.base.base.status = abi::BUILDING;
    }
    need(ctx, 12, 4);
    sink(ctx, &actor);
    1
}

#[test]
fn v5_keeps_the_place_of_a_transparent_sim_and_does_not_wait_for_its_model() -> Result<()> {
    let read = |frame| {
        let source = Source::V5(faded_source);
        read_frame(source, frame, &|_, _| true, &|_, _| true)
    };
    for (frame, opacity) in [(1, 0.5), (2, 0.)] {
        let (inputs, stats) = read(frame)?;
        assert_eq!(inputs[&4].look, ghosts::Look::living(opacity));
        assert_eq!(inputs[&4].pose.world[3], [3., 4., 5.]);
        assert_eq!(stats.placed, 1);
    }
    let (inputs, stats) = read(3)?;
    assert!(inputs.is_empty());
    assert_eq!((stats.building, stats.detail_pending), (1, false));
    let (inputs, _) = read(4)?;
    assert!(inputs[&4].check().is_err());
    assert!(read(1)?.0[&4].check().is_ok());
    Ok(())
}

extern "system" fn ghost_source(
    frame: u64,
    need: Option<NeedSimModelV1>,
    sink: Option<abi::SimSinkV6>,
    ctx: *mut c_void,
) -> i32 {
    let (Some(need), Some(sink)) = (need, sink) else {
        return -1;
    };
    let actor = ghost_actor(frame);
    need(ctx, 12, 4);
    sink(ctx, &actor);
    1
}

fn ghost_actor(frame: u64) -> SimActorV6 {
    SimActorV6 {
        base: SimActorV5 {
            base: SimActorV4 {
                base: SimActorV3 {
                    base: held_actor(&[]),
                    rotations: [].as_slice().into(),
                },
                translations: [].as_slice().into(),
            },
            opacity: 0.5,
        },
        ghost: [5, 0x2010],
        shader_seconds: if frame == 1 { 7.5 } else { f32::NAN },
    }
}

extern "system" fn reaching_source(
    frame: u64,
    need: Option<NeedSimModelV1>,
    sink: Option<abi::SimSinkV7>,
    ctx: *mut c_void,
) -> i32 {
    static TARGET: SimIkTargetV1 = SimIkTargetV1 {
        priority: 3,
        chain: 5,
        index: 1,
        slot: 9,
        external: 1,
        translation: [1., 2., 3.],
        rotation: [0., 0., 0., 1.],
    };
    extern "system" fn add_target(ctx: *mut c_void, actor: *const SimActorV6) {
        // SAFETY: ghost_source lends the record and gives back this context,
        // which holds the outer sink and its own context for the whole visit.
        let (base, (sink, ctx)) = unsafe {
            (
                std::ptr::read(actor),
                *ctx.cast::<(abi::SimSinkV7, *mut c_void)>(),
            )
        };
        let ik_targets = std::slice::from_ref(&TARGET).into();
        let occult = abi::ALIEN;
        let actor = SimActorV7 {
            base,
            ik_targets,
            occult,
        };
        sink(ctx, &actor);
    }
    extern "system" fn all(_: *mut c_void, _: u64, _: u32) -> i32 {
        1
    }
    let (Some(need), Some(sink)) = (need, sink) else {
        return -1;
    };
    need(ctx, 12, 4);
    let mut inner = (sink, ctx);
    let inner = std::ptr::from_mut(&mut inner).cast();
    ghost_source(frame, Some(all), Some(add_target), inner)
}

#[test]
fn v7_brings_the_ik_targets_with_the_rest_of_v6() -> Result<()> {
    let source = Source::V7(reaching_source);
    let (inputs, _) = read_frame(source, 1, &|_, _| true, &|_, _| true)?;
    let [target] = inputs[&4].pose.ik_targets[..] else {
        panic!("one target");
    };
    assert_eq!((target.priority, target.chain, target.slot), (3, 5, 9));
    assert_eq!(target.translation, [1., 2., 3.]);
    assert_eq!(inputs[&4].look.occult, abi::ALIEN);
    assert_eq!(inputs[&4].look.ghost, [5, 0x2010]);
    Ok(())
}

#[test]
fn v6_brings_the_ghost_look_and_its_clock() -> Result<()> {
    let read = |frame| {
        let source = Source::V6(ghost_source);
        read_frame(source, frame, &|_, _| true, &|_, _| true)
    };
    let (inputs, _) = read(1)?;
    let expected = ghosts::Look {
        opacity: 0.5,
        ghost: [5, 0x2010],
        shader_seconds: 7.5,
        occult: 0,
    };
    assert_eq!(inputs[&4].look, expected);
    assert!(read(2)?.0[&4].check().is_err());
    Ok(())
}

/// The frame number is the occult look of its only Sim.
extern "system" fn occult_source(
    frame: u64,
    need: Option<NeedSimModelV1>,
    sink: Option<abi::SimSinkV7>,
    ctx: *mut c_void,
) -> i32 {
    let (Some(need), Some(sink)) = (need, sink) else {
        return -1;
    };
    let actor = abi::SimActorV7 {
        base: ghost_actor(1),
        ik_targets: [].as_slice().into(),
        occult: frame as u32,
    };
    need(ctx, 12, 4);
    sink(ctx, &actor);
    1
}

#[test]
fn v7_brings_the_occult_look() -> Result<()> {
    for look in [0, abi::VAMPIRE, abi::GENIE, abi::WEREWOLF, abi::ALIEN] {
        let source = Source::V7(occult_source);
        let (inputs, _) = read_frame(source, look.into(), &|_, _| true, &|_, _| true)?;
        assert_eq!(inputs[&4].look.occult, look);
        assert!(inputs[&4].pose.ik_targets.is_empty());
        assert_eq!(inputs[&4].look.ghost, [5, 0x2010]);
    }
    Ok(())
}
