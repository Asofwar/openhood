use super::*;
use crate::object_audio::Source;
use crate::saved_camera::SavedCameraView;

pub(super) const OWNER: u64 = 42;
const START: &str = "Audio_StartObjectSoundImpl";

pub(super) fn mount() -> Result<SavedNativeReader> {
    let mounted = mount_uninitialized()?;
    assert!(begin_initialization(mounted.handle()));
    // The silent samples last a third of a millisecond. The clock stands
    // still, so that only `advance_frames` of a test can end them.
    update(|reader| {
        reader.sound_epoch = std::time::Instant::now() + std::time::Duration::from_secs(86_400);
        reader.sound_frame = 0;
    });
    Ok(mounted)
}

fn mount_uninitialized() -> Result<SavedNativeReader> {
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
    SavedNativeReader::mount(world, [], vec![], 1, vec![], Default::default(), None)
}

pub(super) fn update(f: impl FnOnce(&mut Reader)) {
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

#[test]
fn nonretained_requests_take_the_range_from_the_view_of_the_player() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount()?;
    update(|reader| {
        reader.sound_sources.insert("shot".into(), Source::Deleted);
    });
    let at = |x| SavedCameraView {
        eye: [x, 0., 0.],
        target: [x, 0., -1.],
    };
    let scripts = |x| camera::set_position_and_target(at(x).eye, at(x).target);
    scripts(0.);
    camera::tests::publish(Some(at(201.)));
    assert_eq!(start_object_sound(OWNER, "shot", 0, START), 0);
    scripts(201.);
    camera::tests::publish(Some(at(0.)));
    assert_eq!(start_object_sound(OWNER, "shot", 0, START), 1);
    camera::tests::publish(None);
    assert_eq!(start_object_sound(OWNER, "shot", 0, START), 0);
    Ok(())
}

#[test]
fn a_jump_of_the_scripts_takes_the_sound_along_before_the_window_answers() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount()?;
    update(|reader| {
        reader.sound_sources.insert("shot".into(), Source::Deleted);
    });
    let at = |x| SavedCameraView {
        eye: [x, 0., 0.],
        target: [x, 0., -1.],
    };
    // A voice at the object is out of reach of who is 50 m away.
    let hears = || {
        let spatial = oh_audio::Spatial::new(1., 50., 1., false);
        let place = crate::object_audio::audio_position([0.; 3]);
        let readers = READERS.lock().unwrap();
        !readers
            .active
            .as_ref()
            .unwrap()
            .sounds
            .culls(&spatial, place)
    };
    camera::set_position_and_target(at(201.).eye, at(201.).target);
    camera::tests::publish(Some(at(201.)));
    assert!(!hears());
    // The window takes the view of the player back only at its next frame.
    camera::set_position_and_target(at(0.).eye, at(0.).target);
    assert_eq!(start_object_sound(OWNER, "shot", 0, START), 1);
    assert!(hears());
    Ok(())
}

#[test]
fn a_sample_the_mixer_cannot_decode_is_refused_once() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let failed = |key: &str| {
        crate::object_audio::sample_failed(key.into(), None, &anyhow::anyhow!("corrupt"));
    };
    failed("of the world before");
    let mounted = mount_uninitialized()?;
    // While the world loads nothing is counted, and nothing is lost.
    failed("a");
    loading_audio();
    update(|reader| assert!(reader.unimplemented.is_empty()));
    assert!(begin_initialization(mounted.handle()));
    for (key, count) in [("a", 1), ("b", 1), ("a", 2)] {
        update(|reader| {
            advance_sound_clock(reader);
            advance_sound_clock(reader);
            assert_eq!(reader.unimplemented.get("Audio_Mixer"), Some(&count));
        });
        failed(key);
    }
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
            model_flags: 0,
            lite: None,
            stays_afar: false,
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
    crate::resources::player_vfs()?;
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

/// Every voice event the scripts name and every suffix the sim modifier
/// adds to it. An event may be missing or closed, but never unsupported.
#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_BOOT_SCRATCH for installed audio"]
fn installed_script_voices_are_supported_for_every_sim() -> Result<()> {
    let mut names: Vec<String> = [
        "snoreA",
        "snoreC",
        "playtag_runA",
        "playtag_runC",
        "playchase_meanC",
        "mean_chasedA",
        "mean_chasedC",
        "shower_singA",
        "shower_singC",
        "shower_sing_procA",
        "shower_sing_procC",
    ]
    .map(|name| format!("vo_{name}"))
    .into();
    for style in ["norm", "sloppy"] {
        for pet in ["", "G", "K", "R", "D", "S"] {
            names.push(format!("vo_give_treat_{style}{pet}"));
        }
    }
    for target in ["toddler", "sim"] {
        for style in ["", "_sloppy"] {
            for pet in ["S", "D"] {
                names.push(format!("vo_lick_{target}{style}{pet}"));
            }
        }
    }
    for country in ["c", "e", "f"] {
        for lesson in ["A", "_badA", "_romA", "_rom_badA", "C", "_badC"] {
            names.push(format!("vo_sing_learn{country}{lesson}"));
        }
        for song in ["romer", "frnder"] {
            for mood in ["frndlyA", "borA", "frndlyC", "borC"] {
                names.push(format!("vo_sing_{song}_{country}_{mood}"));
            }
        }
    }
    for bird in ["a", "b", "c"] {
        for speech in ["angry", "greet", "happy", "love", "scared", "song"] {
            for age in ["A", "C"] {
                names.push(format!("vo_bird_teach_lp{bird}_{speech}{age}"));
            }
        }
    }
    let mut suffixes: Vec<String> = ["ka", "ra", "ga", "da", "sa", "wa", "ha", "rr"]
        .map(String::from)
        .into();
    for sim in ["b", "p", "c", "m", "f"] {
        for voice in ["", "a", "b", "c"] {
            suffixes.push(format!("{sim}{voice}"));
        }
    }
    let vfs = crate::resources::player_vfs()?;
    // An empty name is no event either.
    let empty = crate::object_audio::resolve(vfs, "", Some(3))?;
    assert!(matches!(empty, Source::Unplayable));
    let (mut playable, mut absent) = (0, 0);
    let mut unsupported = Vec::new();
    for name in &names {
        let mut found = false;
        for suffix in &suffixes {
            let event = format!("{name}_{suffix}");
            match crate::object_audio::resolve(vfs, &event, Some(3))? {
                Source::Resident(_) => {
                    found = true;
                    playable += 1;
                }
                Source::Unsupported(check) => unsupported.push(format!("{event}: {check}")),
                _ => absent += 1,
            }
        }
        if !found {
            eprintln!("no voice for {name}");
        }
    }
    eprintln!("{playable} playable, {absent} without a voice");
    assert!(unsupported.is_empty(), "{unsupported:?}");
    assert!(playable > 0);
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
    assert_eq!(start_sound("no_such_event"), 1001);
    assert_eq!(start_sound_at_position("no_such_event", [1., 2., 3.]), 1002);
    update(|reader| {
        reader.sounds.process_completions();
        assert_eq!(
            reader.sounds.take_finished(),
            [(1, Some(OWNER)), (1001, None), (1002, None)]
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
    assert_eq!((sting, flat), (1001, 1002));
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
    // The ID has no sound any more, so a second start ends the same way.
    assert_eq!(start_sound_by_id(ids[0]), 1);
    update(|reader| {
        reader.sounds.process_completions();
        assert_eq!(reader.sounds.take_finished(), [(ids[0], None)]);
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
            .insert("odd".into(), Source::Unsupported("sample_key"));
    });
    assert_eq!(start_sound("odd"), 1001);
    assert_eq!(create_sound("odd"), 1002);
    assert!(!can_post_load(mounted.handle()));
    update(|reader| {
        assert_eq!(reader.unimplemented.get("Audio_StartSoundImpl"), Some(&1));
        assert_eq!(reader.unimplemented.get("Audio_CreateSoundImpl"), Some(&1));
        reader.sounds.process_completions();
        assert!(reader.sounds.take_finished().is_empty());
    });
    assert_eq!(
        script_sound_refusal_line("Audio_StartSoundImpl", "sample_key", "odd", ""),
        "AUDIO_FAIL entry=Audio_StartSoundImpl check=sample_key name=\"odd\""
    );
    assert_eq!(
        script_sound_refusal_line(
            "Audio_StartSoundAtPositionImpl",
            "sample_key",
            "odd",
            " position=[1.0, 2.0, 3.0]"
        ),
        "AUDIO_FAIL entry=Audio_StartSoundAtPositionImpl check=sample_key name=\"odd\" \
         position=[1.0, 2.0, 3.0]"
    );
    drop(mounted);
    Ok(())
}

#[test]
fn an_event_without_distance_response_ignores_the_point_it_is_started_at() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    insert_silent("flat");
    let far = start_sound_at_position("flat", [9_000., 0., 9_000.]);
    assert_eq!(far, 1001);
    update(|reader| {
        assert!(reader.sounds.is_active(far));
        assert_eq!(reader.sounds.effect_position(far), None);
    });
    assert!(can_post_load(mounted.handle()));
    assert_eq!(stop_sound(far), 1);
    assert_eq!(finished(), [(far, None)]);
    Ok(())
}

/// The seasons scripts start these at the lightning's position.
#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_BOOT_SCRATCH for installed audio"]
fn installed_thunder_sounds_at_any_distance() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    for name in ["thunder_near", "thunder_medium", "thunder_far"] {
        let handle = start_sound_at_position(name, [700., 50., 700.]);
        assert_ne!(handle, 0, "{name}");
        update(|reader| {
            assert!(reader.sounds.is_active(handle), "{name}");
            let mut frames = vec![[0.; 2]; 48_000];
            reader.sounds.render(&mut frames);
            assert!(frames.iter().flatten().any(|&s| s != 0.), "{name}");
        });
        stop_sound(handle);
    }
    // The one positional event of the set.
    assert_ne!(start_sound_at_position("thunder_future", [0.; 3]), 0);
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

#[test]
fn a_refused_request_names_the_check_and_its_arguments() {
    let request = SoundRequest {
        entry: START,
        owner: OWNER,
        target: None,
        name: "base_tv",
        flags: 1,
        clip: None,
    };
    assert_eq!(
        request.refusal_line("base_tv", ""),
        "AUDIO_FAIL entry=Audio_StartObjectSoundImpl check=base_tv object=000000000000002A \
         target=none name=\"base_tv\" flags=1"
    );
    let request = SoundRequest {
        target: Some(7),
        name: "shot",
        flags: 0,
        ..request
    };
    assert_eq!(
        request.refusal_line("unreadable_event", " event=\"shot_b\""),
        "AUDIO_FAIL entry=Audio_StartObjectSoundImpl check=unreadable_event \
         object=000000000000002A target=0000000000000007 name=\"shot\" flags=0 event=\"shot_b\""
    );
    let request = SoundRequest {
        entry: CLIP_SOUND,
        clip: Some(CLIP),
        ..request
    };
    assert_eq!(
        request.refusal_line("voice", ""),
        "AUDIO_FAIL entry=clip_event check=voice object=000000000000002A \
         target=0000000000000007 name=\"shot\" flags=0 clip=6B20C4F3:00000000:0000000000000005"
    );
}

pub(super) fn finished() -> Vec<(u32, Option<u64>)> {
    let mut ended = Vec::new();
    update(|reader| {
        reader.sounds.process_completions();
        ended = reader.sounds.take_finished();
    });
    ended
}

fn insert_silent(event: &str) {
    update(|reader| {
        reader.sound_sources.insert(
            event.into(),
            Source::Resident(crate::object_audio::Resident::silent(None)),
        );
    });
}

#[test]
fn stopping_a_failed_create_leaves_its_id_to_a_later_start() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    update(|reader| {
        reader
            .sound_sources
            .insert("no_such_event".into(), Source::Unplayable);
    });
    let id = create_sound("no_such_event");
    assert_eq!(stop_sound(id), 1);
    assert!(finished().is_empty());
    assert_eq!(start_sound_by_id(id), 1);
    assert_eq!(finished(), [(id, None)]);
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

#[test]
fn stopping_a_created_sound_completes_it_and_returns_its_id() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    insert_silent("flat");
    // More sounds than the pool has IDs.
    for _ in 0..1001 {
        let id = create_sound("flat");
        assert_ne!(id, 0);
        assert_eq!(stop_sound(id), 1);
        assert_eq!(finished(), [(id, None)]);
    }
    update(|reader| assert!(reader.created_sounds.is_empty()));
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

#[test]
fn starting_an_id_without_a_sound_reports_its_end() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    assert_eq!(start_sound_by_id(1500), 1);
    assert_eq!(finished(), [(1500, None)]);
    // The report returns no ID to the pool: the next ones stay in order.
    insert_silent("flat");
    assert_eq!(create_sound("flat"), 1001);
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

#[test]
fn starting_the_id_of_a_live_sound_again_is_a_named_refusal() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    let mut id = 0;
    update(|reader| id = reader.sounds.reserve_global("live"));
    assert_eq!(start_sound_by_id(id), 1);
    assert!(finished().is_empty());
    assert!(!can_post_load(mounted.handle()));
    update(|reader| {
        assert_eq!(
            reader.unimplemented.get("Audio_StartSoundByIdImpl"),
            Some(&1)
        );
    });
    drop(mounted);
    Ok(())
}

#[test]
fn a_stopped_sound_array_returns_its_id_without_a_completion() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    // No child of this array finds its object, so only the array has an ID.
    let first = sound_arrays::start("song", "flat", &[7]);
    assert_eq!(first, 1001);
    // An array is no sound: a sound stop with its ID leaves it alone.
    assert_eq!(stop_sound(first), 1);
    update(|reader| assert!(reader.sounds.is_active(first)));
    assert_eq!(sound_arrays::stop(first), 1);
    for _ in 0..1000 {
        let id = sound_arrays::start("song", "flat", &[7]);
        assert_ne!(id, 0);
        assert_eq!(sound_arrays::stop(id), 1);
    }
    assert!(finished().is_empty());
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

#[test]
fn an_ended_array_child_does_not_take_a_later_sound_with_its_id_along() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    insert_silent("flat");
    let array = sound_arrays::start("song", "flat", &[OWNER]);
    let mut child = 0;
    update(|reader| {
        // The array's only child has the first internal ID; it ends here.
        child = reader.sounds.reserve_internal("next", None) - 1;
        assert!(reader.sounds.is_active(child));
        reader.sounds.advance_frames(100);
        forget_finished_sounds(reader);
        assert!(reader.sounds.take_finished().contains(&(child, None)));
        // Every other ID is given out once, then the child's again.
        assert!((0..1000).any(|_| reader.sounds.reserve_internal("later", None) == child));
    });
    assert_eq!(sound_arrays::stop(array), 1);
    update(|reader| assert!(reader.sounds.is_active(child)));
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

/// The scripts' speed levels: paused, normal, double and triple.
fn at_speed(level: i32) {
    crate::game_time::set_level(level);
}

#[test]
fn a_new_voice_ends_the_objects_earlier_voices_and_no_other_sound() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    for event in ["vo_snore", "vo_laugh", "shot"] {
        insert_silent(event);
    }
    for level in [1, 2] {
        at_speed(level);
        let snore = start_object_sound(OWNER, "vo_snore", 0, START);
        let shot = start_object_sound(OWNER, "shot", 0, START);
        let laugh = start_object_sound(OWNER, "vo_laugh", 0, START);
        assert!(snore != 0 && shot != 0 && laugh != 0);
        assert_eq!(finished(), [(snore, Some(OWNER))]);
        stop_object_sound(OWNER, None);
        finished();
    }
    at_speed(1);
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

#[test]
fn a_voice_started_on_pause_leaves_the_earlier_voice() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    insert_silent("vo_snore");
    insert_silent("vo_laugh");
    at_speed(0);
    assert_eq!(start_object_sound(OWNER, "vo_snore", 0, START), 1);
    assert_eq!(start_object_sound(OWNER, "vo_laugh", 0, START), 2);
    at_speed(1);
    assert!(finished().is_empty());
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

#[test]
fn at_triple_speed_a_voice_needs_an_object_without_sounds() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    insert_silent("vo_snore");
    insert_silent("shot");
    at_speed(3);
    let shot = start_object_sound(OWNER, "shot", 0, START);
    assert_ne!(shot, 0);
    for retain in [0, 1] {
        assert_eq!(start_object_sound(OWNER, "vo_snore", retain, START), 0);
    }
    // The rule is for voices only.
    assert_ne!(start_object_sound(OWNER, "shot", 0, START), 0);
    stop_object_sound(OWNER, None);
    finished();
    assert_ne!(start_object_sound(OWNER, "vo_snore", 0, START), 0);
    at_speed(1);
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

#[test]
fn a_voice_without_a_playable_event_completes_and_still_ends_the_earlier_one() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    insert_silent("vo_snore");
    update(|reader| {
        reader
            .sound_sources
            .insert("vo_missing".into(), Source::Unplayable);
    });
    at_speed(1);
    let snore = start_object_sound(OWNER, "vo_snore", 0, START);
    let missing = start_object_sound(OWNER, "vo_missing", 0, START);
    let mut ended = finished();
    ended.sort_unstable();
    assert_eq!(ended, [(snore, Some(OWNER)), (missing, Some(OWNER))]);
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

#[test]
fn a_playing_video_keeps_its_sound_while_its_object_is_out_of_the_scene() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    let owner = create_model(false, true)?;
    add_object_to_scene(owner);
    let mut ids = Vec::new();
    update(|reader| {
        // One video with a sound track and one without.
        let clip = oh_audio::ResidentPcm::new(vec![0.; 16].into(), 48_000, Some(0)).unwrap();
        for track in [Some(clip), None] {
            ids.push(scene_media::video::start_sound(reader, owner, track));
        }
    });
    remove_object_from_manager(owner);
    add_object_to_scene(owner);
    assert!(finished().is_empty());
    update(|reader| {
        assert!(ids.iter().all(|&id| reader.sounds.is_active(id)));
        // Nothing looked the name up as an event of the catalog.
        assert!(reader.sound_sources.is_empty());
    });
    stop_object_sound(owner, Some(ids[0]));
    assert_eq!(finished(), [(ids[0], Some(owner))]);
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

fn insert_loops(events: &[&str]) {
    update(|reader| {
        for &event in events {
            reader.sound_sources.insert(
                event.into(),
                Source::Resident(crate::object_audio::Resident::silent_loop(LONG_FADE)),
            );
        }
    });
}

#[test]
fn a_replaced_voice_fades_out_in_its_place_and_completes_once() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    insert_loops(&["vo_snore", "vo_laugh", "hum"]);
    at_speed(1);
    let snore = start_object_sound(OWNER, "vo_snore", 0, START);
    for _ in 0..6 {
        assert_ne!(start_object_sound(OWNER, "hum", 0, START), 0);
    }
    let laugh = start_object_sound(OWNER, "vo_laugh", 0, START);
    assert_ne!(laugh, 0);
    // The fading voice still takes one of the object's eight places.
    assert!(finished().is_empty());
    assert_eq!(start_object_sound(OWNER, "hum", 0, START), 0);
    fade_out();
    assert_eq!(finished(), [(snore, Some(OWNER))]);
    fade_out();
    assert!(finished().is_empty());
    update(|reader| {
        assert!(!reader.sounds.complete(snore));
        assert!(reader.sounds.is_active(laugh));
    });
    assert_ne!(start_object_sound(OWNER, "hum", 0, START), 0);
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

const WITH_FLAGS: &str = "Audio_StartObjectSoundWithFlagsImpl";

#[test]
fn flag_two_skips_the_camera_range_and_frees_the_id_when_the_sound_ends() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    insert_silent("piano");
    update(|reader| {
        reader.applied_camera = Some(SavedCameraView {
            eye: [900., 0., 0.],
            target: [0.; 3],
        });
    });
    // Only the two lowest flags are read.
    assert_eq!(start_object_sound(OWNER, "piano", 4, WITH_FLAGS), 0);
    // More starts than the object has places: every end frees one.
    for flags in [2, 3].repeat(5) {
        let id = start_object_sound(OWNER, "piano", flags, WITH_FLAGS);
        assert_ne!(id, 0);
        update(|reader| reader.sounds.advance_frames(100));
        assert_eq!(finished(), [(id, Some(OWNER))]);
        update(|reader| assert!(!reader.sounds.complete(id)));
    }
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

#[test]
fn a_sound_with_flag_two_plays_on_while_its_object_is_out_of_the_scene() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    insert_loops(&["piano"]);
    for flags in [2, 3] {
        let owner = create_model(false, true)?;
        add_object_to_scene(owner);
        let id = start_object_sound(owner, "piano", flags, WITH_FLAGS);
        assert_ne!(id, 0);
        remove_object_from_manager(owner);
        fade_out();
        assert!(finished().is_empty());
        add_object_to_scene(owner);
        update(|reader| assert!(reader.sounds.is_active(id)));
        stop_object_sound(owner, Some(id));
        fade_out();
        assert_eq!(finished(), [(id, Some(owner))]);
    }
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

#[test]
fn an_inactive_object_keeps_a_flag_two_request_as_an_ordinary_retained_one() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    insert_loops(&["piano"]);
    for flags in [2, 3] {
        let owner = create_model(false, true)?;
        let id = start_object_sound(owner, "piano", flags, WITH_FLAGS);
        assert_ne!(id, 0);
        update(|reader| {
            assert_eq!(reader.sounds.pending(owner).next(), Some((id, "piano")));
        });
        add_object_to_scene(owner);
        update(|reader| assert!(reader.sounds.pending(owner).next().is_none()));
        // The flag is not kept with the request: leaving stops the sound.
        remove_object_from_manager(owner);
        fade_out();
        assert_eq!(finished(), [(id, Some(owner))]);
        add_object_to_scene(owner);
        update(|reader| assert!(reader.sounds.is_active(id)));
    }
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

#[test]
fn a_video_whose_sound_ends_first_leaves_its_place_to_the_next_ones() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    let clip = oh_audio::ResidentPcm::new(vec![0.; 16].into(), 48_000, None).unwrap();
    for _ in 0..10 {
        let mut id = 0;
        update(|reader| {
            id = scene_media::video::start_sound(reader, OWNER, Some(clip.clone()));
            reader.sounds.advance_frames(100);
        });
        assert_ne!(id, 0);
        assert_eq!(finished(), [(id, Some(OWNER))]);
        // The picture ends later and stops the sound it had.
        stop_object_sound(OWNER, Some(id));
        assert!(finished().is_empty());
    }
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

/// The gift pile starts an empty name on a sim the player does not control.
#[test]
fn an_empty_name_takes_an_id_and_completes_without_a_voice() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    for flags in [0, 1, 2] {
        let id = start_object_sound(OWNER, "", flags, START);
        assert_ne!(id, 0);
        assert_eq!(finished(), [(id, Some(OWNER))]);
        update(|reader| assert!(!reader.sounds.complete(id)));
    }
    update(|reader| {
        reader.applied_camera = Some(SavedCameraView {
            eye: [900., 0., 0.],
            target: [0.; 3],
        });
    });
    assert_eq!(start_object_sound(OWNER, "", 0, START), 0);
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

#[test]
fn at_triple_speed_a_returning_voice_is_dropped_behind_another_sound() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    insert_loops(&["vo_shower", "hum"]);
    for (first, second, voice_stays) in [("vo_shower", "hum", true), ("hum", "vo_shower", false)] {
        let owner = create_model(false, true)?;
        let ids = [first, second].map(|name| start_object_sound(owner, name, 1, START));
        at_speed(3);
        add_object_to_scene(owner);
        at_speed(1);
        // The dropped voice sends no completion.
        assert!(finished().is_empty());
        update(|reader| {
            assert!(reader.sounds.is_active(ids[0]));
            assert_eq!(reader.sounds.is_active(ids[1]), voice_stays);
        });
    }
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

/// An object in the scene whose looped event has ended by itself.
fn owner_of_an_ended_loop() -> Result<(u64, u32)> {
    let owner = create_model(false, true)?;
    update(|reader| {
        reader
            .sound_sources
            .insert("loop".into(), Source::QualityRejected);
    });
    add_object_to_scene(owner);
    let id = start_object_sound(owner, "loop", 1, START);
    assert_eq!(finished(), [(id, Some(owner))]);
    Ok((owner, id))
}

#[test]
fn an_ended_loop_stopped_in_the_scene_is_dropped_when_its_object_returns() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    let (owner, id) = owner_of_an_ended_loop()?;
    stop_object_sound(owner, Some(id));
    assert!(finished().is_empty());
    remove_object_from_manager(owner);
    add_object_to_scene(owner);
    assert!(finished().is_empty());
    assert!(can_post_load(mounted.handle()));
    // None of the object's eight places is taken any more.
    for _ in 0..8 {
        assert_ne!(start_object_sound(owner, "loop", 1, START), 0);
    }
    Ok(())
}

#[test]
fn a_stop_outside_the_scene_completes_an_ended_loop_and_drops_it() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    // By its ID, and with every sound of the object.
    for all in [false, true] {
        let (owner, id) = owner_of_an_ended_loop()?;
        remove_object_from_manager(owner);
        stop_object_sound(owner, (!all).then_some(id));
        assert_eq!(finished(), [(id, Some(owner))]);
        add_object_to_scene(owner);
        assert!(finished().is_empty());
        for _ in 0..8 {
            assert_ne!(start_object_sound(owner, "loop", 1, START), 0);
        }
        finished();
    }
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

/// Longer than any test takes: the sound clock follows real time.
const LONG_FADE: u64 = 60 * 48_000;

/// An object in the scene with a sounding loop that fades out when stopped.
fn owner_of_a_sounding_loop() -> Result<(u64, u32)> {
    let owner = create_model(false, true)?;
    update(|reader| {
        reader.sound_sources.insert(
            "hum".into(),
            Source::Resident(crate::object_audio::Resident::silent_loop(LONG_FADE)),
        );
    });
    add_object_to_scene(owner);
    let id = start_object_sound(owner, "hum", 1, START);
    assert_ne!(id, 0);
    assert!(finished().is_empty());
    update(|reader| assert!(reader.sounds.is_active(id)));
    Ok((owner, id))
}

fn fade_out() {
    update(|reader| reader.sounds.advance_frames(LONG_FADE));
}

#[test]
fn a_stop_during_the_fade_outside_the_scene_completes_once_at_its_end() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    for all in [false, true] {
        let (owner, id) = owner_of_a_sounding_loop()?;
        remove_object_from_manager(owner);
        for _ in 0..2 {
            stop_object_sound(owner, (!all).then_some(id));
            assert!(finished().is_empty());
        }
        fade_out();
        assert_eq!(finished(), [(id, Some(owner))]);
        // The stopped loop is gone: nothing starts when the object returns.
        add_object_to_scene(owner);
        update(|reader| assert!(!reader.sounds.is_active(id)));
        fade_out();
        assert!(finished().is_empty());
    }
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

#[test]
fn a_stop_outside_the_scene_leaves_the_sound_of_another_object_alone() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    let (away, own) = owner_of_a_sounding_loop()?;
    let (_, foreign) = owner_of_a_sounding_loop()?;
    remove_object_from_manager(away);
    stop_object_sound(away, Some(foreign));
    fade_out();
    // Only the loop of the object that left has faded out.
    assert_eq!(finished(), [(own, Some(away))]);
    update(|reader| assert!(reader.sounds.is_active(foreign)));
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

#[test]
fn a_loop_nobody_stopped_sounds_again_under_its_id_when_its_object_returns() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    let (owner, id) = owner_of_a_sounding_loop()?;
    remove_object_from_manager(owner);
    fade_out();
    assert_eq!(finished(), [(id, Some(owner))]);
    add_object_to_scene(owner);
    // A voice took the record, and only a stop ends it.
    update(|reader| assert!(reader.sounds.pending(owner).next().is_none()));
    fade_out();
    assert!(finished().is_empty());
    update(|reader| assert!(reader.sounds.is_active(id)));
    stop_object_sound(owner, Some(id));
    fade_out();
    assert_eq!(finished(), [(id, Some(owner))]);
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

/// What the finished sink saw: the sound, its owner and whether the owner's
/// proxy was already handed over for its `Dispose`.
static DELIVERED: Mutex<Vec<(u32, u64, bool)>> = Mutex::new(Vec::new());

/// A sound whose finished callback destroys an object, and that object.
static DESTROYS: Mutex<Option<(u32, u64)>> = Mutex::new(None);

extern "system" fn deliver_outside_the_lock(id: u32, owner: u64, _: u32) {
    // A callback may call back into the world.
    let readers = READERS.try_lock().expect("the world lock is held");
    // No test hands proxies to managed code, so an attempt is counted here.
    let disposed = readers.active.as_ref().is_some_and(|reader| {
        reader
            .unimplemented
            .contains_key("Simulator_DestroyObjectImpl")
    });
    drop(readers);
    DELIVERED.lock().unwrap().push((id, owner, disposed));
    let destroys = DESTROYS.lock().unwrap().take_if(|(sound, _)| *sound == id);
    if let Some((_, object)) = destroys {
        crate::object_factory::destroy(object);
    }
}

#[test]
fn destroying_an_object_calls_its_finished_callbacks_before_its_script_is_disposed() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    crate::sound_callbacks::oh_audio_enable_finished(Some(deliver_outside_the_lock));
    let (owner, first) = owner_of_a_sounding_loop()?;
    let second = start_object_sound(owner, "hum", 1, START);
    let (_, foreign) = owner_of_a_sounding_loop()?;
    DELIVERED.lock().unwrap().clear();
    crate::object_factory::destroy(owner);
    assert_eq!(
        *DELIVERED.lock().unwrap(),
        [(first, owner, false), (second, owner, false)]
    );
    fade_out();
    assert!(finished().is_empty());
    update(|reader| assert!(reader.sounds.is_active(foreign)));
    drop(mounted);
    Ok(())
}

#[test]
fn a_callback_that_destroys_an_object_does_not_outrun_that_objects_finished_sound() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    crate::sound_callbacks::oh_audio_enable_finished(Some(deliver_outside_the_lock));
    for pass in [process_sound_completions, loading_audio] {
        let mounted = mount()?;
        let (first, first_id) = owner_of_a_sounding_loop()?;
        let (second, second_id) = owner_of_a_sounding_loop()?;
        // Both loops end before the pass, and neither leaves a record.
        stop_object_sound(first, Some(first_id));
        stop_object_sound(second, Some(second_id));
        fade_out();
        update(|reader| reader.sounds.process_completions());
        DELIVERED.lock().unwrap().clear();
        *DESTROYS.lock().unwrap() = Some((first_id, second));
        pass();
        assert_eq!(
            *DELIVERED.lock().unwrap(),
            [(first_id, first, false), (second_id, second, false)]
        );
        update(|reader| {
            assert!(!reader.dynamic.contains_key(&second));
            assert!(reader.sounds.take_finished().is_empty());
        });
        drop(mounted);
    }
    Ok(())
}

#[test]
fn a_sound_whose_sample_is_absent_completes_with_its_id() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    update(|reader| {
        let mut playlist = crate::object_audio::Resident::absent();
        playlist.playlist = true;
        for (name, voice) in [
            ("song", crate::object_audio::Resident::absent()),
            ("playlist", playlist),
        ] {
            reader
                .sound_sources
                .insert(name.into(), Source::Resident(voice));
        }
    });
    assert_eq!(start_object_sound(OWNER, "song", 1, START), 1);
    assert_eq!(start_object_sound(OWNER, "playlist", 1, START), 2);
    let global = start_sound("song");
    let created = create_sound("song");
    assert_eq!(start_sound_by_id(created), 1);
    update(|reader| {
        reader.sounds.process_completions();
        assert_eq!(
            reader.sounds.take_finished(),
            [
                (1, Some(OWNER)),
                (2, Some(OWNER)),
                (global, None),
                (created, None)
            ]
        );
    });
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

const SAMPLE_END: u64 = oh_audio::SAMPLE_RATE as u64;

/// Two samples of a second that play in turn on one ID.
fn playlist() -> Source {
    let mut voice = crate::object_audio::Resident::seconds(2);
    voice.playlist = true;
    Source::Resident(voice)
}

#[test]
fn an_ambient_playlist_continues_on_its_id() -> Result<()> {
    use oh_audio::ambience::AmbienceHost;
    const EVENT: u64 = 0xD036_CF91_0000_0007;
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    update(|reader| {
        reader.ambient_sources.insert(EVENT, playlist());
        let mut host = ambience::Voices {
            sounds: &mut reader.sounds,
            sources: &mut reader.ambient_sources,
        };
        let id = host.start(EVENT, None).expect("the ambient voice starts");
        for _ in 0..3 {
            reader.sounds.advance_frames(SAMPLE_END);
            assert!(reader.sounds.is_active(id));
            continue_playlists(reader);
            assert!(reader.sounds.is_active(id));
            assert!(reader.sounds.take_finished().is_empty());
        }
        // The mount of another world forgets the events; without the game's
        // packages this one is not found again and the voice ends unheard.
        reader.ambient_sources.clear();
        reader.sounds.advance_frames(SAMPLE_END);
        continue_playlists(reader);
        reader.sounds.process_completions();
        assert!(!reader.sounds.is_active(id));
        assert!(reader.unimplemented.is_empty());
    });
    assert!(can_post_load(mounted.handle()));
    Ok(())
}

const CLIP: Tgi = Tgi {
    type_id: oh_formats::types::CLIP,
    group: 0,
    instance: 5,
};

/// The next sample of a playlist belongs to whoever started it.
#[test]
fn a_playlist_of_a_clip_is_only_reported() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount()?;
    for (of_clip, refused) in [(true, None), (false, Some(1)), (true, Some(1))] {
        update(|reader| {
            reader.sound_sources.insert("list".into(), playlist());
        });
        let id = if of_clip {
            start_clip_sound(OWNER, None, "list", CLIP)
        } else {
            start_object_sound(OWNER, "list", 0, START)
        };
        assert_ne!(id, 0);
        update(|reader| {
            let broken = Source::Unsupported("sample_key");
            reader.sound_sources.insert("list".into(), broken);
            reader.sounds.advance_frames(SAMPLE_END);
            continue_playlists(reader);
            reader.sounds.process_completions();
            assert_eq!(reader.sounds.take_finished(), [(id, Some(OWNER))]);
            assert_eq!(reader.unimplemented.get("Audio_Playlist").copied(), refused);
            assert_eq!(reader.clip_failures.len(), 1);
        });
    }
    Ok(())
}

#[test]
fn unknown_names_of_clips_are_counted_and_never_refused() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount()?;
    update(|reader| {
        // The installed game changes the names of steps, so this is none of them.
        for name in ["unknown_clip", ""] {
            reader.sound_sources.insert(name.into(), Source::Unplayable);
        }
    });
    for _ in 0..12 {
        start_clip_sound(OWNER, None, "unknown_clip", CLIP);
    }
    start_clip_sound(OWNER, None, "", CLIP);
    start_object_sound(OWNER, "unknown_clip", 0, START);
    update(|reader| {
        let counted: Vec<_> = reader.unresolved_clip_sounds.iter().collect();
        assert_eq!(counted, [(&"unknown_clip".to_owned(), &12)]);
        assert!(reader.unimplemented.is_empty());
        assert!(reader.clip_failures.is_empty());
    });
    Ok(())
}

#[test]
fn a_playlist_is_refused_only_where_its_start_would_be() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    for (then, refused) in [
        (Source::Unplayable, false),
        (Source::Deleted, false),
        (Source::QualityRejected, false),
        (Source::Unsupported("sample_key"), true),
    ] {
        update(|reader| {
            reader.sound_sources.insert("list".into(), playlist());
        });
        let id = start_object_sound(OWNER, "list", 1, START);
        update(|reader| {
            reader.sound_sources.insert("list".into(), then);
            reader.sounds.advance_frames(SAMPLE_END);
            continue_playlists(reader);
            reader.sounds.process_completions();
            assert_eq!(reader.sounds.take_finished(), [(id, Some(OWNER))]);
            assert_eq!(!reader.unimplemented.is_empty(), refused);
        });
    }
    drop(mounted);
    Ok(())
}
