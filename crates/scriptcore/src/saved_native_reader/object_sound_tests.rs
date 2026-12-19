use super::*;
use crate::object_audio::Source;
use crate::saved_camera::SavedCameraView;

const OWNER: u64 = 42;
const START: &str = "Audio_StartObjectSoundImpl";

fn mount() -> Result<SavedNativeReader> {
    let object = NativeObjectState {
        guid: OWNER,
        group: 1,
        group_origin: [0.; 3],
        group_heading: 0.,
        destination_frame: Some(Default::default()),
        spatial: Default::default(),
        sacs: false,
        audio: true,
        lighting_dimmer: None,
        catalog: None,
        preset: None,
        visual: None,
        slot_resource: None,
        managed_record: None,
        location: None,
        transform: Some(NativeTransform {
            position: [0.; 3],
            rotation: [0., 0., 0., 1.],
            parent: None,
        }),
    };
    let world = NativeObjects::from_saved([object])?;
    let mounted = SavedNativeReader::mount(world, [], vec![], 1, vec![], Default::default(), None)?;
    assert!(begin_initialization(mounted.handle()));
    Ok(mounted)
}

fn update(f: impl FnOnce(&mut Reader)) {
    let mut readers = READERS.lock().unwrap_or_else(PoisonError::into_inner);
    f(readers.active.as_mut().unwrap());
}

#[test]
fn nonretained_requests_check_camera_range_before_reserving_an_id() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    update(|reader| {
        reader.sound_sources.insert("shot".into(), Source::Deleted);
        reader.applied_camera = Some(SavedCameraView {
            eye: [120., 160., 1.],
            target: [0.; 3],
        });
    });
    assert_eq!(start_object_sound(OWNER, "shot", 0, START), 0);
    assert_eq!(start_object_sound(OWNER, "shot", 1, START), 1);
    update(|reader| reader.applied_camera.as_mut().unwrap().eye[2] = 0.);
    assert_eq!(start_object_sound(OWNER, "shot", 0, START), 2);
    update(|reader| {
        reader.sounds.process_completions();
        assert_eq!(
            reader.sounds.take_finished(),
            [(1, Some(OWNER)), (2, Some(OWNER))]
        );
        reader.sounds.reactivate(OWNER);
        assert_eq!(
            reader.sounds.pending(OWNER).collect::<Vec<_>>(),
            [(1, "shot")]
        );
        assert!(!reader.sounds.complete(2));
    });
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

fn create_model(transform: bool, audio: bool) -> Result<u64> {
    use oh_world::native_objects::appearance::Appearance;

    let catalog = Tgi {
        type_id: oh_formats::types::OBJD,
        group: 0,
        instance: 9,
    };
    let object = stage_object(
        catalog,
        None,
        None,
        None,
        transform,
        Appearance::from_catalog(true, true),
    )?;
    scene_entry::configure(
        object,
        scene_entry::Receivers {
            realtime: false,
            sim_pose: false,
            physics: false,
            audio,
            effect: false,
            tree: false,
            allow_hiding: true,
        },
    )?;
    assert!(publish_object(object));
    Ok(object.guid)
}

#[test]
fn a_model_without_transform_or_audio_uses_no_id() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    let owner = create_model(false, false)?;
    add_object_to_scene(owner);
    for retain in [0, 1] {
        assert_eq!(start_object_sound(owner, "shot", retain, START), 0);
    }
    update(|reader| {
        assert!(reader.sound_sources.is_empty());
        reader.sound_sources.insert("shot".into(), Source::Deleted);
    });
    assert_eq!(start_object_sound(OWNER, "shot", 0, START), 1);
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

#[test]
fn a_transform_adds_audio_and_entry_enables_transient_events_within_camera_range() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    let owner = create_model(true, false)?;
    assert_eq!(start_object_sound(owner, "shot", 0, START), 0);
    update(|reader| {
        reader.sound_sources.insert("shot".into(), Source::Deleted);
        reader.applied_camera = Some(SavedCameraView {
            eye: [3., 4., 206.],
            target: [0.; 3],
        });
    });
    assert_eq!(
        add_object_to_managers(owner, 1, [3., 4., 5.], [0., 0., 1.]),
        1
    );
    assert_eq!(start_object_sound(owner, "shot", 0, START), 0);
    update(|reader| reader.applied_camera.as_mut().unwrap().eye[2] = 205.);
    assert_eq!(start_object_sound(owner, "shot", 0, START), 1);
    update(|reader| {
        report_unmanaged(reader);
        reader.sounds.process_completions();
        assert_eq!(reader.sounds.take_finished(), [(1, Some(owner))]);
        assert!(!reader.sounds.complete(1));
    });
    remove_object_from_manager(owner);
    assert_eq!(start_object_sound(owner, "shot", 0, START), 0);
    assert_eq!(destroy_dynamic(owner), Some(true));
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

#[test]
fn explicit_scene_entry_submits_each_retained_request_once_with_the_reserved_id() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    let owner = create_model(false, true)?;
    update(|reader| {
        reader
            .sound_sources
            .insert("loop".into(), Source::QualityRejected);
    });
    assert_eq!(start_object_sound(owner, "loop", 1, START), 1);
    update(|reader| assert_eq!(reader.sounds.pending(owner).next(), Some((1, "loop"))));
    add_object_to_scene(owner);
    update(|reader| {
        assert!(reader.sounds.pending(owner).next().is_none());
        reader.sounds.process_completions();
        assert_eq!(reader.sounds.take_finished(), [(1, Some(owner))]);
    });
    add_object_to_scene(owner);
    update(|reader| {
        report_unmanaged(reader);
        reader.sounds.process_completions();
        assert!(reader.sounds.take_finished().is_empty());
    });
    assert_eq!(start_object_sound(owner, "loop", 0, START), 2);
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

#[test]
fn inactive_components_ignore_nonretained_sounds_without_using_an_id() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    update(|reader| {
        reader
            .sound_sources
            .insert("shot".into(), Source::QualityRejected);
        reader.unmanaged.insert(OWNER, false);
    });
    assert_eq!(start_object_sound(OWNER, "shot", 0, START), 0);
    update(|reader| {
        reader.unmanaged.remove(&OWNER);
    });
    assert_eq!(start_object_sound(OWNER, "shot", 0, START), 1);
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_BOOT_SCRATCH for installed audio"]
fn installed_ghost_locomotion_starts_a_positional_voice_without_retaining_it() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    let handle = start_object_sound(OWNER, "ghost_locomotion", 0, START);
    assert_ne!(handle, 0);
    update(|reader| {
        assert!(matches!(
            reader.sound_sources.get("ghost_locomotion"),
            Some(Source::Resident(event)) if event.spatial.is_some()
        ));
        assert!(reader.sounds.is_active(handle));
        let mut frames = vec![[0.; 2]; 48_000];
        reader.sounds.render(&mut frames);
        assert!(frames.iter().flatten().any(|&sample| sample != 0.));
    });
    stop_object_sound(OWNER, Some(handle));
    update(|reader| {
        reader
            .sounds
            .advance_frames(10 * u64::from(oh_audio::SAMPLE_RATE));
        reader.sounds.process_completions();
        assert_eq!(reader.sounds.take_finished(), [(handle, Some(OWNER))]);
        assert!(!reader.sounds.complete(handle));
    });
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

#[test]
fn an_unplayable_event_keeps_its_id_and_completes_without_a_refusal() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    update(|reader| {
        reader
            .sound_sources
            .insert("no_such_event".into(), Source::Unplayable);
    });
    // An object sound and a script sound of an unknown event.
    assert_eq!(start_object_sound(OWNER, "no_such_event", 1, START), 1);
    assert_eq!(start_sound("no_such_event"), 2);
    assert_eq!(start_sound_at_position("no_such_event", [1., 2., 3.]), 3);
    update(|reader| {
        reader.sounds.process_completions();
        assert_eq!(
            reader.sounds.take_finished(),
            [(1, Some(OWNER)), (2, None), (3, None)]
        );
    });
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

#[test]
fn a_positional_event_started_without_a_position_completes_without_a_voice() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    update(|reader| {
        let spatial = oh_audio::Spatial::new(1., 100., 1., false);
        reader.sound_sources.insert(
            "sting".into(),
            Source::Resident(crate::object_audio::Resident::silent(Some(spatial))),
        );
        reader.sound_sources.insert(
            "flat".into(),
            Source::Resident(crate::object_audio::Resident::silent(None)),
        );
    });
    let sting = start_sound("sting");
    let flat = start_sound("flat");
    assert_eq!((sting, flat), (1, 2));
    update(|reader| {
        reader.sounds.process_completions();
        // Only the positional event ended; the flat one is playing.
        assert_eq!(reader.sounds.take_finished(), [(sting, None)]);
        assert!(reader.sounds.is_active(flat));
    });
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

#[test]
fn a_created_sound_that_cannot_play_ends_only_when_started_by_id() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    update(|reader| {
        let spatial = oh_audio::Spatial::new(1., 100., 1., false);
        let sources = [
            // A created sound has no position, so a positional event fails.
            (
                "sting",
                Source::Resident(crate::object_audio::Resident::silent(Some(spatial))),
            ),
            ("no_such_event", Source::Unplayable),
            ("closed", Source::Deleted),
            ("rejected", Source::QualityRejected),
        ];
        for (name, source) in sources {
            reader.sound_sources.insert(name.into(), source);
        }
    });
    let ids = ["sting", "no_such_event", "closed", "rejected"].map(create_sound);
    assert!(ids.iter().all(|&id| id != 0));
    // The failed create is not a refusal and sends no completion.
    assert!(can_post_load(mounted.handle()));
    update(|reader| {
        reader.sounds.process_completions();
        assert!(reader.sounds.take_finished().is_empty());
    });
    // Starting such an ID finds no sound: it completes without a voice.
    for id in ids {
        assert_eq!(start_sound_by_id(id), 1);
    }
    update(|reader| {
        reader.sounds.process_completions();
        assert_eq!(reader.sounds.take_finished(), ids.map(|id| (id, None)));
        assert!(ids.iter().all(|&id| !reader.sounds.is_active(id)));
    });
    // A second start of the same ID does nothing.
    assert_eq!(start_sound_by_id(ids[0]), 1);
    update(|reader| {
        reader.sounds.process_completions();
        assert!(reader.sounds.take_finished().is_empty());
    });
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

#[test]
fn a_refused_script_sound_is_counted_and_names_its_check() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    update(|reader| {
        reader
            .sound_sources
            .insert("odd".into(), Source::Unsupported("no_samples"));
    });
    assert_eq!(start_sound("odd"), 1);
    assert_eq!(create_sound("odd"), 2);
    assert!(!can_post_load(mounted.handle()));
    update(|reader| {
        assert_eq!(reader.unimplemented.get("Audio_StartSoundImpl"), Some(&1));
        assert_eq!(reader.unimplemented.get("Audio_CreateSoundImpl"), Some(&1));
        reader.sounds.process_completions();
        assert!(reader.sounds.take_finished().is_empty());
    });
    assert_eq!(
        script_sound_refusal_line("Audio_StartSoundImpl", "no_samples", "odd", ""),
        "AUDIO_FAIL entry=Audio_StartSoundImpl check=no_samples name=\"odd\""
    );
    assert_eq!(
        script_sound_refusal_line(
            "Audio_StartSoundAtPositionImpl",
            "non_positional",
            "odd",
            " position=[1.0, 2.0, 3.0]"
        ),
        "AUDIO_FAIL entry=Audio_StartSoundAtPositionImpl check=non_positional name=\"odd\" \
         position=[1.0, 2.0, 3.0]"
    );
    drop(mounted);
    Ok(())
}

#[test]
fn a_refused_request_names_the_check_and_its_arguments() {
    let request = SoundRequest {
        entry: START,
        owner: OWNER,
        target: None,
        name: "shot",
        flags: 2,
    };
    assert_eq!(
        request.refusal_line("flags", ""),
        "AUDIO_FAIL entry=Audio_StartObjectSoundImpl check=flags object=000000000000002A \
         target=none name=\"shot\" flags=2"
    );
    let request = SoundRequest {
        target: Some(7),
        flags: 0,
        ..request
    };
    assert_eq!(
        request.refusal_line("unreadable_event", " event=\"shot_b\""),
        "AUDIO_FAIL entry=Audio_StartObjectSoundImpl check=unreadable_event \
         object=000000000000002A target=0000000000000007 name=\"shot\" flags=0 event=\"shot_b\""
    );
}
