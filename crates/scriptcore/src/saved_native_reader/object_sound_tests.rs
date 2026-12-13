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
