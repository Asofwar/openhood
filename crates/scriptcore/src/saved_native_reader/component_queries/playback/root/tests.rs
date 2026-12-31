use super::super::tests::fixture_actor as actor;
use super::*;
use crate::saved_native_reader::component_queries::{playback, SavedComponents};
use crate::saved_native_reader::route_animation::RootMotion;
use crate::saved_native_reader::{
    NativeObjectState, NativeObjects, SavedNativeReader, READERS, TEST_WORLD,
};
use crate::saved_sacs::ActiveClip;
use crate::saved_sacs::Turn;
use oh_world::native_objects::{NativeParent, NativeSpatialComponents};
use std::collections::HashMap;
use std::f32::consts::{FRAC_1_SQRT_2, FRAC_PI_2};
use std::sync::Arc;

/// Half a second in which the root goes 1 m to its left and 2 m ahead and
/// makes a quarter turn to the right: the way onto a bed.
pub(in super::super) fn onto_the_bed() -> Vec<u8> {
    let mut body = Vec::from(*b"_pilC3S_");
    for word in [2, 0, 0.125f32.to_bits(), 5, 2, 0, 56, 96, 48, 53] {
        body.extend(u32::to_le_bytes(word));
    }
    body.extend(b"pose\0ma\0");
    const ROOT: u32 = 0x2af0_a8ae;
    // Offset, target, bias, scale, number of keys and encoding.
    for (offset, scale, format) in [(96u32, 2f32, 0x0112_0005u32), (136, 1., 0x0214_0005)] {
        for word in [offset, ROOT, 0, scale.to_bits(), format] {
            body.extend(word.to_le_bytes());
        }
    }
    for frame in 0..5u16 {
        // Bit 0 turns the sign of X.
        let part = |share: f32| (share * f32::from(frame) / 4. * 1023.).round() as u32;
        body.extend([frame, 1].iter().flat_map(|v| v.to_le_bytes()));
        body.extend((part(0.5) | part(1.) << 20).to_le_bytes());
    }
    for frame in 0..5u16 {
        let (sin, cos) = (f32::from(frame) / 8. * FRAC_PI_2).sin_cos();
        let packed = |v: f32| (v * 4095.).round() as u16;
        let words = [frame, 0, 0, packed(sin), 0, packed(cos)];
        body.extend(words.iter().flat_map(|v| v.to_le_bytes()));
    }
    let mut bytes = vec![0; 56];
    bytes[..4].copy_from_slice(&oh_formats::types::CLIP.to_le_bytes());
    bytes[8..12].copy_from_slice(&(body.len() as u32).to_le_bytes());
    bytes[12..16].copy_from_slice(&44u32.to_le_bytes());
    bytes[28] = 2;
    bytes.extend(body);
    bytes
}

fn carrying(speed: f32) -> Actor {
    let root = RootMotion::read(&onto_the_bed());
    assert!(root.is_some());
    Actor {
        root,
        ..actor(11, speed)
    }
}

#[track_caller]
fn assert_at(way: NativeTransform, position: [f32; 3], rotation: [f32; 4]) {
    let sides = way.position.into_iter().zip(position);
    let turns = way.rotation.into_iter().zip(rotation);
    for (a, b) in sides.chain(turns) {
        assert!(
            (a - b).abs() < 2e-3,
            "{way:?} is not {position:?} {rotation:?}"
        );
    }
}

const TURN: [f32; 4] = [0., FRAC_1_SQRT_2, 0., FRAC_1_SQRT_2];

/// The whole way is the same in one frame and in many, and it ends with the
/// clip however far the last frame reaches.
#[test]
fn a_clip_takes_its_owner_along_its_whole_way() {
    for frame in [0.5, 0.125, 0.07, 2.] {
        let mut t = AnimationTracks::default();
        t.play(4, carrying(1.));
        for _ in 0..12 {
            t.advance(frame);
        }
        assert_at(t.playback.take_way().unwrap(), [-1., 0., 2.], TURN);
        t.advance(1.);
        assert_eq!(t.playback.take_way(), None);
    }
}

#[test]
fn the_way_follows_the_speed_the_side_and_the_rounds_of_the_clip() {
    let mut t = AnimationTracks::default();
    t.play(4, carrying(0.5));
    t.advance(0.5);
    let (sin, cos) = (FRAC_PI_2 / 4.).sin_cos();
    assert_at(
        t.playback.take_way().unwrap(),
        [-0.5, 0., 1.],
        [0., sin, 0., cos],
    );

    // The other side of a double bed.
    let mut t = AnimationTracks::default();
    let ticket = ActiveClip {
        mirrored: true,
        ..ActiveClip::default()
    };
    t.queue_sacs(4, carrying(1.), Turn::AtOnce, Arc::new(ticket));
    t.advance(0.5);
    let [x, y, z, w] = TURN;
    assert_at(t.playback.take_way().unwrap(), [1., 0., 2.], [x, -y, z, w]);

    // The second round starts where the first one ended.
    let mut t = AnimationTracks::default();
    let mut twice = carrying(1.);
    twice.rounds.asked = 2;
    t.play(4, twice);
    t.advance(1.);
    assert_at(
        t.playback.take_way().unwrap(),
        [1., 0., 3.],
        [0., 1., 0., 0.],
    );
}

/// A clip without end from a save, which stood in the round `played`.
#[test]
fn a_clip_without_end_keeps_the_whole_step_over_each_repeat() {
    for played in [0, 1, 7] {
        let mut t = AnimationTracks::default();
        let mut endless = carrying(1.);
        endless.rounds.asked = 0;
        endless.rounds.played = played;
        t.play(4, endless);
        t.advance(0.25);
        // Half of this round, and half of the next.
        t.advance(0.5);
        t.advance(0.25);
        let way = t.playback.take_way().unwrap();
        assert_at(way, [1., 0., 3.], [0., 1., 0., 0.]);
    }
}

#[test]
fn a_clip_above_keeps_the_owner_in_place() {
    // Bones above hide the lower root, also with a pose that is only held.
    let mut t = AnimationTracks::default();
    t.play(4, carrying(1.));
    t.play(5, actor(12, 1.));
    t.advance(0.25);
    assert_eq!(t.playback.take_way(), None);
    t.stop(5);
    t.advance(0.25);
    let way = t.playback.take_way().unwrap();
    let half = way.position[0].hypot(way.position[2]);
    assert!((half - 1.118).abs() < 2e-3, "{way:?}");

    // A mask that leaves the root out lets the clip below through.
    let sample = |priority, weight| SimSampleV1 {
        priority,
        weight,
        ..SimSampleV1::default()
    };
    let step = NativeTransform {
        position: [0., 0., 4.],
        ..STILL
    };
    let samples = [sample(4, 1.), sample(5, 1.)];
    let z = |top: f32| {
        let way = mix(&samples, &[], &[(4, 1., step)], share(top));
        way.unwrap().position[2]
    };
    assert_eq!([z(0.), z(0.25), z(1.)], [4., 3., 0.]);
}

fn share(top: f32) -> impl Fn(&SimSampleV1) -> f32 {
    move |sample| if sample.priority == 5 { top } else { 1. }
}

fn body(guid: u64, position: [f32; 3], rotation: [f32; 4]) -> NativeObjectState {
    NativeObjectState {
        guid,
        group: 23,
        group_origin: [0.; 3],
        group_heading: 0.,
        destination_frame: Some(Default::default()),
        spatial: NativeSpatialComponents::default(),
        lighting_dimmer: None,
        sacs: false,
        audio: false,
        catalog: None,
        preset: None,
        visual: None,
        slot_resource: None,
        managed_record: Some(guid as u32),
        transform: Some(NativeTransform {
            position,
            rotation,
            parent: None,
        }),
        location: None,
    }
}

/// A Sim at the side of a bed on a turned lot ends up on it, and one who
/// hangs on another object keeps the link.
#[test]
fn the_owner_stands_where_the_clip_left_him() -> anyhow::Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // A quarter turn: his forward is the world X axis.
    let free = body(1, [5., 1., 9.], TURN);
    let mut holder = body(2, [50., 0., 50.], TURN);
    holder.spatial.slots = true;
    let mut held = body(3, [0.; 3], STILL.rotation);
    held.transform.as_mut().unwrap().parent = Some(NativeParent {
        guid: 2,
        slot_hash: 4,
        flags: [1, 0],
    });
    let frame = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.]];
    let world = NativeObjects::from_saved_with_slots([free, holder, held], [((2, 4), frame)])?;
    let _mounted =
        SavedNativeReader::mount(world, [], Vec::new(), 23, Vec::new(), HashMap::new(), None)?;
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        for guid in [1, 3] {
            let mut components = SavedComponents::default();
            let mut tracks = AnimationTracks::default();
            tracks.play(4, carrying(1.));
            components.animation = Some(tracks);
            reader.components.insert(guid, components);
        }
    }
    for _ in 0..20 {
        assert!(playback::advance(1. / 30., 1. / 30.));
    }
    let readers = READERS.lock().unwrap();
    let world = &readers.active.as_ref().unwrap().world;
    // 2 m ahead is +X here, and 1 m to the left is +Z.
    for (guid, expected) in [(1, [7., 1., 10.]), (3, [52., 0., 51.])] {
        let pose = world.world_pose(guid).unwrap();
        for (a, b) in pose.position.into_iter().zip(expected) {
            assert!((a - b).abs() < 3e-3, "{guid}: {pose:?}");
        }
        let ahead = pose.transform_point([0., 0., 1.]);
        assert!((ahead[2] - expected[2] + 1.).abs() < 3e-3, "{ahead:?}");
    }
    let handle = world.handle_for_guid(3).unwrap();
    let parent = world.get(handle).unwrap().transform.unwrap().parent;
    assert_eq!(parent.map(|link| link.guid), Some(2));
    Ok(())
}

/// Both clips carry their owner in full, however they share the pose.
#[test]
fn two_clips_that_overlap_take_their_owner_as_far_as_one_after_the_other() {
    let way = |enter: f32| {
        let mut tracks = AnimationTracks::default();
        tracks.queue_sacs(4, carrying(1.), Turn::AtOnce, Arc::default());
        tracks.mark_interruptible(4, false);
        let next = ActiveClip {
            change: crate::saved_sacs::Change {
                enter,
                ..Default::default()
            },
            ..ActiveClip::default()
        };
        tracks.queue_sacs(4, carrying(1.), Turn::UnlessYielding, Arc::new(next));
        for _ in 0..20 {
            tracks.advance(0.0625);
        }
        tracks.playback.carried.unwrap().position
    };
    let (hard, soft) = (way(0.), way(0.25));
    let far = |way: [f32; 3]| way[0].hypot(way[2]);
    assert!(far(hard) > 3.);
    assert!((far(hard) - far(soft)).abs() < 0.5, "{hard:?} {soft:?}");
}

/// The old clip goes its whole way although the mask of the new one leaves
/// the root out, and the other way round it does not move its owner.
#[test]
fn a_clip_on_its_way_out_carries_its_owner_by_its_own_mask() {
    let samples = [3, 4].map(|priority| SimSampleV1 {
        priority,
        weight: 1.,
        ..SimSampleV1::default()
    });
    let step = |z| NativeTransform {
        position: [0., 0., z],
        ..STILL
    };
    let z = |old: f32, new: f32| {
        let steps = [(3, 1., step(8.)), (4, 1., step(1.))];
        let share = |sample: &SimSampleV1| if sample.priority == 4 { new } else { 1. };
        let way = mix(&samples, &[(4, old, step(4.))], &steps, share);
        way.unwrap().position[2]
    };
    assert_eq!(
        [z(1., 1.), z(1., 0.), z(0., 1.), z(0., 0.)],
        [5., 4., 1., 8.]
    );
    assert_eq!([z(0.5, 0.5), z(1., 0.5)], [6.5, 4.5]);
}
