use super::*;
use crate::saved_native_reader::{
    component_queries::SavedComponents, SavedNativeReader, TEST_WORLD,
};
use oh_formats::save_native::sacs::{GraphDefinitions, State as GraphState};
use oh_world::native_objects::{NativeObjectState, NativeObjects};
use std::sync::Arc;
use std::time::Duration;

const MODEL: u64 = 0x1_0000_002a;
const OTHER: u64 = 0x2_0000_002a;
const NO_ANIMATION: u64 = 0x3_0000_002a;

fn rig(guid: u64) -> Tgi {
    Tgi {
        type_id: oh_formats::types::RIG,
        group: 0,
        instance: guid,
    }
}

fn mount() -> anyhow::Result<SavedNativeReader> {
    let objects =
        NativeObjects::from_saved([MODEL, OTHER, NO_ANIMATION].map(|guid| NativeObjectState {
            guid,
            group: 13,
            group_origin: [0.; 3],
            group_heading: 0.,
            destination_frame: None,
            spatial: Default::default(),
            sacs: true,
            audio: false,
            lighting_dimmer: None,
            catalog: None,
            preset: None,
            visual: None,
            slot_resource: None,
            managed_record: None,
            location: None,
            transform: None,
        }))?;
    let mounted =
        SavedNativeReader::mount(objects, [], vec![], 13, vec![], Default::default(), None)?;
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    for guid in [MODEL, OTHER, NO_ANIMATION] {
        let mut item = SavedComponents::created_object(guid != NO_ANIMATION);
        item.apply_animation_options(true, true);
        reader.components.insert(guid, item);
        // An Animation component without a rig is refused every role.
        if guid != NO_ANIMATION {
            reader.animation_rigs.insert(guid, (rig(guid), false));
        }
    }
    Ok(mounted)
}

fn driver(guid: u64, key: Tgi, priority: i32) -> u32 {
    queue_graph(guid, key, priority, None)
}

fn queue_graph(guid: u64, key: Tgi, priority: i32, clip: Option<Tgi>) -> u32 {
    use oh_formats::save_native::sacs::{Action, ClipSource};
    let state = |flags, next| GraphState {
        flags,
        successors: vec![next],
        overlay: 6,
        roots: vec![],
        nodes: Default::default(),
    };
    let handle = sacs::acquire::acquire_driver_with(guid, key, priority, |_| {
        let mut play = state(1, 1);
        let mut empty_states = std::collections::BTreeSet::from([1]);
        if let Some(clip) = clip {
            play.roots.push(5);
            play.nodes.insert(
                5,
                Action::Animate {
                    ik: Default::default(),
                    actor: Some(4),
                    clip: Some(ClipSource::Key(clip)),
                    mask: None,
                    flags: 1,
                    priority: 11,
                    blend: [0; 2],
                    speed: 1.5f32.to_bits(),
                    links: vec![],
                },
            );
        } else {
            empty_states.insert(2);
        }
        Ok(Some(Arc::new(GraphDefinitions {
            flags: 0,
            clip_names: Default::default(),
            name: 123,
            actors: [4].into(),
            parameters: Default::default(),
            states: [1, 2].into(),
            transitions: [(1, state(3, 2)), (2, play)].into(),
            empty_states,
            play_states: Default::default(),
            priority: 10000,
            overlay: 2,
        })))
    });
    crate::saved_native_reader::set_driver_actor(handle, 4, guid);
    sacs::enter_sacs_state(handle, 4, 1);
    assert_eq!(sacs::request_state(handle, 4, 2, 0x42, 0, 0, 0), 0);
    handle
}

#[test]
fn paused_install_starts_a_real_clip_and_preserves_its_playback_time() -> anyhow::Result<()> {
    use crate::saved_native_reader::component_queries::playback;
    use oh_dbpf::{Package, PackageWriter};
    let _serial = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let clip = Tgi {
        type_id: oh_formats::types::CLIP,
        group: 9,
        instance: 0x1234_5678,
    };
    let mut writer = PackageWriter::new();
    writer.add(clip, &playback::fixture_clip(9, 0.125), true)?;
    writer.add(rig(MODEL), b"rig", false)?;
    let package = Arc::new(Package::from_bytes(writer.finish()?)?);
    let _resources = crate::save_resource_scope::mount_saved_world(package, None, None)?;
    let world = mount()?;
    let samples = || {
        READERS.lock().unwrap().active.as_ref().unwrap().components[&MODEL]
            .samples()
            .unwrap_or_default()
    };
    queue_graph(MODEL, idle_graph(), -2, Some(clip));
    assert!(samples().is_empty());
    install(MODEL);
    let first = samples();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].clip_instance, clip.instance);
    assert_eq!(first[0].clip_group, clip.group);
    assert_eq!(first[0].seconds, 0.);
    assert!(playback::advance(0., 0.125));
    assert_eq!(samples()[0].seconds, 0.1875);
    install(MODEL);
    assert_eq!(samples()[0].seconds, 0.1875);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn install_only_advances_the_first_matching_graph() -> anyhow::Result<()> {
    let _serial = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mounted = mount()?;
    let key = idle_graph();
    let other = driver(OTHER, key, -2);
    let different = driver(MODEL, Tgi { group: 7, ..key }, -2);
    let first = driver(MODEL, key, 3);
    let second = driver(MODEL, key, -2);
    let flags = || {
        READERS.lock().unwrap().active.as_ref().unwrap().components[&MODEL]
            .animation_flags()
            .unwrap()
    };
    let pending = || {
        READERS
            .lock()
            .unwrap()
            .active
            .as_ref()
            .unwrap()
            .pending_sacs_entries
            .clone()
    };
    let initial = flags();
    install(MODEL as u32 as u64);
    assert_eq!(flags(), initial);
    assert_eq!(pending(), [other, different, first, second]);
    install(MODEL);
    install(MODEL);
    assert_eq!(flags(), initial | PIE_MENU_POSE);
    assert_eq!(pending(), [other, different, second]);
    assert_eq!(
        READERS
            .lock()
            .unwrap()
            .active
            .as_ref()
            .unwrap()
            .runtime_drivers
            .len(),
        4
    );
    assert_eq!(parameters(MODEL, 0, &fixture()).unwrap().is_active, 1);
    assert_eq!(parameters(OTHER, 0, &fixture()).unwrap().is_active, 0);
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn scale_changes_only_the_mask_and_resets_with_the_world() -> anyhow::Result<()> {
    let _serial = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mounted = mount()?;
    let profile = fixture();
    let snapshot = || parameters(MODEL, 0, &profile).unwrap();
    install(MODEL);
    install(NO_ANIMATION);
    set_target([2., 1.]);
    let first = snapshot();
    assert_eq!(first.is_active, 1);
    assert_eq!(first.gaze, [4., 3., 19.]);
    assert_eq!(parameters(NO_ANIMATION, 0, &profile).unwrap().is_active, 0);
    assert!(parameters(0, 0, &profile).is_none());
    for value in [0., -1., 3., 4., f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        set_scale(1.75);
        assert_eq!(
            snapshot(),
            PieMenuV1 {
                radius: first.radius * 1.75,
                ..first
            }
        );
        set_scale(value);
        assert_eq!(snapshot(), first);
    }
    set_scale(0.75);
    drop(mounted);
    assert!(parameters(MODEL, 0, &profile).is_none());
    let _next = mount()?;
    let reset = snapshot();
    assert_eq!(reset.radius, profile.mask.radius);
    assert_eq!(reset.is_active, 0);
    Ok(())
}

fn fixture() -> Profile {
    Profile {
        camera: None,
        axes: [2., 3.],
        depth: 19.,
        eye_limit: 0.45,
        human: profile::Motion {
            head_rate: 2.,
            eye_rate: 5.,
            angles: [0.1, -0.25],
        },
        pet: profile::Motion {
            head_rate: 1.,
            eye_rate: 2.,
            angles: [0.125; 2],
        },
        mask: profile::Mask {
            radius: 0.375,
            human: [10., 11., 12., 13., 14.],
            pet: [
                [[1., 2.], [3., 4.]],
                [[5., 6.], [7., 8.]],
                [[9., 10.], [11., 12.]],
                [[13., 14.], [15., 16.]],
            ],
        },
    }
}

#[test]
fn private_pose_uses_unscaled_scene_time_once_per_frame() {
    let profile = fixture();
    let mut state = State::default();
    let start = Instant::now();
    state.aim([1., 2.], start);
    let first = state.sample(&profile, 0, true, start);
    assert_eq!(first.angles, [0.2, -1.5]);
    assert_eq!(first.gaze, [2., 6., 19.]);
    state.aim([-1., 4.], start);
    assert_eq!(state.sample(&profile, 0, true, start), first);
    let now = start + Duration::from_millis(250);
    let next = state.sample(&profile, 0, true, now);
    assert_eq!(next.angles, [0., -2.25]);
    assert_eq!(next.gaze, [-2., 12., 19.]);
    assert_eq!(state.sample(&profile, 0, true, now), next);
    let pet = state.sample(&profile, 0x302, true, now + Duration::from_secs(2));
    assert_eq!(pet.angles, [-0.25, 1.5]);
    assert_eq!(pet.gaze, [-2., 12., 19.]);
}

#[test]
fn material_survives_absent_node_and_selects_species_and_age() {
    let profile = fixture();
    let mut state = State::default();
    for (ags, y, z) in [
        (2, 10., 0.),
        (0x1104, 11., 0.),
        (0x108, 12., 0.),
        (0x140, 13., 0.),
        (0x120, 14., 0.),
        (0x202, 1., 2.),
        (0x220, 3., 4.),
        (0x304, 5., 6.),
        (0x340, 7., 8.),
        (0x404, 9., 10.),
        (0x420, 11., 12.),
        (0x504, 13., 14.),
        (0x520, 15., 16.),
        (0x8000, 0., 0.),
    ] {
        let value = state.sample(&profile, ags, false, Instant::now());
        assert_eq!(
            value,
            PieMenuV1 {
                radius: profile.mask.radius,
                fade_y: y,
                fade_z: z,
                ..PieMenuV1::default()
            }
        );
    }
}
