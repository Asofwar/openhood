//! Integration of installed Pet slots with live Swarm graphs, without loading a save.
use super::*;
use crate::saved_native_reader::{
    component_queries::{playback::ROUTE_PRIORITY, SavedComponents},
    look_target, SavedNativeReader, TEST_WORLD,
};
use crate::sim_frame::SimSampleV1;
use crate::sim_models;
use oh_dbpf::Tgi;
use oh_formats::types;
use oh_world::native_objects::{
    NativeGroupFrame, NativeObjectState, NativeSpatialComponents, NativeTransform,
};

const PARENT: u64 = 42;

#[test]
fn mosaic_follows_both_guid_words_without_loading_images() -> Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut actor = pet(Tgi {
        type_id: 0,
        group: 0,
        instance: 0,
    });
    let id = 0x4321_abcd_fedc_ba98_u64;
    actor.guid = id;
    actor.slot_resource = None;
    actor.spatial.slots = false;
    let _reader = SavedNativeReader::mount(
        NativeObjects::from_saved([actor])?,
        [],
        vec![],
        7,
        vec![],
        HashMap::new(),
        None,
    )?;
    let effect = create(Some("simCensorFX".into()));
    ensure!(effect != 0);
    let start = EffectCommand::Start {
        transition: 0,
        notify: false,
    };
    ensure!(transition(effect, start) == 1);
    let pending = snapshot_frame().context("unbound mosaic")?;
    assert_eq!(pending.mosaics, [0]);
    assert!(pending.sprites.is_empty() && pending.models.is_empty() && !pending.incomplete);
    let bind =
        |id: u64| parameters::integers(effect, 9, Some(Some(vec![id as i32, (id >> 32) as i32])));
    assert_eq!(bind(id), 1);
    assert_eq!(snapshot_frame().unwrap().mosaics, [id]);
    assert_eq!(transition(effect, EffectCommand::Stop { transition: 1 }), 1);
    assert!(snapshot_frame().unwrap().mosaics.is_empty());
    assert_eq!(transition(effect, start), 1);
    assert_eq!(snapshot_frame().unwrap().mosaics, [id]);
    assert_eq!(bind(u64::MAX), 1);
    assert_eq!(snapshot_frame().unwrap().mosaics, [0]);
    Ok(())
}

fn pet(slots: Tgi) -> NativeObjectState {
    NativeObjectState {
        guid: PARENT,
        group: 1,
        group_origin: [0.; 3],
        group_heading: 0.,
        destination_frame: Some(NativeGroupFrame::default()),
        spatial: NativeSpatialComponents {
            sim: true,
            slots: true,
            model: true,
            ..Default::default()
        },
        lighting_dimmer: None,
        sacs: false,
        audio: false,
        catalog: None,
        preset: None,
        visual: None,
        slot_resource: Some(slots),
        managed_record: None,
        transform: Some(NativeTransform {
            position: [4., 1., 5.],
            rotation: [0., 0., 0., 1.],
            parent: None,
        }),
        location: None,
    }
}

fn start(slot: u32, name: &str) -> Result<u64> {
    let guid = create(Some(name.to_owned()));
    let zero = [0f32; 3];
    ensure!(guid != 0);
    // SAFETY: Both arguments are three native floats borrowed for this synchronous call.
    #[allow(unsafe_code)]
    let ok = unsafe {
        crate::slots::attach_to_slot_with_offset(
            guid,
            PARENT,
            slot,
            [0, 1],
            [zero.as_ptr().cast(); 2],
            0.,
        )
    };
    ensure!(ok == 1, "slot attachment failed");
    ensure!(
        transition(
            guid,
            EffectCommand::Start {
                transition: 0,
                notify: false
            }
        ) == 1
    );
    Ok(guid)
}

#[test]
#[ignore = "requires installed Pets, Generations and the original Swarm library"]
fn installed_pet_slots_follow_three_trails_and_a_memory_on_the_same_actor() -> Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _models = sim_models::SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut server =
        oh_assets::AssetServer::new(crate::resources::open_player_vfs()?, 1, 32 << 20)?;
    oh_assets::character_assembly::register(&mut server)?;
    let vfs = server.vfs();
    let outfit = vfs
        .iter_type(types::SIMO)
        .find_map(|entry| {
            let bytes = vfs.read(&entry).ok()?;
            let appearance = oh_formats::sim_presets::parse_simo(&bytes).ok()?.appearance;
            (appearance.species == Some(0x500) && appearance.age == 0x20).then_some(entry.tgi())
        })
        .context("installed adult small dog outfit")?;
    let instance = crate::clip_ids::name_hash(b"alRig");
    let rig = *vfs
        .instance_matches(types::RIG, instance)
        .first()
        .context("pet skeleton")?;
    let slots = *vfs
        .instance_matches(types::RSLT, instance)
        .first()
        .context("pet slots")?;
    let table = oh_formats::lot::parse_slot_table(&vfs.read(&slots)?)?;
    let bytes = vfs.read(&rig)?;
    let skeleton = oh_formats::rig::parse(&bytes)?;
    let slot = |name: &str| -> Result<u32> {
        let bone = skeleton
            .bones
            .iter()
            .find(|b| b.name == name)
            .context("missing pet joint")?;
        Ok(table
            .effects
            .iter()
            .chain(&table.containment)
            .find(|s| s.bone_hash == bone.hash)
            .context("missing pet slot")?
            .name_hash)
    };
    let mounted = SavedNativeReader::mount(
        NativeObjects::from_saved([pet(slots.tgi())])?,
        [],
        vec![],
        1,
        vec![],
        Default::default(),
        None,
    )?;
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        reader.animation_rigs.insert(PARENT, (rig.tgi(), true));
        reader
            .components
            .insert(PARENT, SavedComponents::created_sim(outfit, true));
        ensure!(reader.particle_scene.set_view([4., 2., -2.], [0., 0., 1.]));
    }
    let _jobs = sim_models::begin(mounted.handle(), [PARENT]);
    let sim = sim_models::SavedSim {
        guid: PARENT,
        outfit: Some(outfit),
        bytes: None,
    };
    ensure!(sim_models::assemble(&server, mounted.handle(), &[sim]).built == 1);
    let walk = crate::clip_ids::clip_instance_from_name("al_walk2trot_0_x").context("dog walk")?;
    let clip = vfs
        .instance_matches(types::CLIP, walk)
        .first()
        .context("dog walk clip")?
        .tgi();
    let sample = SimSampleV1 {
        priority: ROUTE_PRIORITY,
        clip_group: clip.group,
        clip_instance: clip.instance,
        seconds: 0.25,
        weight: 1.,
        ..Default::default()
    };
    let set_tracks = |reader: &mut crate::saved_native_reader::Reader, tracks: &[SimSampleV1]| {
        reader
            .components
            .get_mut(&PARENT)
            .unwrap()
            .animation_mut()
            .unwrap()
            .route_samples(1, tracks);
    };
    // The actor already has a sampled controller when the scripts attach
    // all four effects between two particle updates.
    set_tracks(READERS.lock().unwrap().active.as_mut().unwrap(), &[sample]);
    let mut owners = Vec::new();
    for joint in [
        "b__Spine0Lumbar_slot",
        "b__Spine3Shoulder_slot",
        "b__RumpTarget_slot",
    ] {
        owners.push(start(slot(joint)?, "ep5fleas_buff")?);
    }
    let head = slot("b__DomeTarget_slot")?;
    let memory = start(head, "ep4MemoriesUnhappyFx")?;
    set_auto_destroy(memory, true);
    ensure!(!particle_frame().context("initial particle frame")?.2);
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        let moving = reader
            .world
            .world_pose(memory)
            .context("sampled head joint")?;
        for tracks in [&[][..], &[sample]] {
            set_tracks(reader, tracks);
            attachment::refresh(reader);
            let actual = reader
                .world
                .world_pose(memory)
                .context("updated head joint")?;
            assert_eq!(actual == moving, !tracks.is_empty());
            let joint = look_target::with_pose(reader, PARENT, |skeleton, pose| {
                let hash = table.named_slot(head).unwrap().bone_hash;
                let index = skeleton.slot(hash).context("head joint")?;
                let frame = reader.world.world_pose(PARENT).unwrap();
                let [x, y, z, _] = pose.world()[index].transpose().to_cols_array_2d();
                let point = frame.transform_affine([x, y, z]).map(|row| row[3]);
                // A shared snapshot must also work during another target lookup.
                assert_eq!(look_target::current(reader, PARENT, head, 0.)?, Some(point));
                look_target::with_pose(reader, PARENT, |_, again| {
                    ensure!(std::ptr::eq(again, pose));
                    Ok(())
                })?
                .context("missing cached pose")?;
                Ok(point)
            })?;
            assert_eq!(joint, Some(actual.position));
        }
        let invalid = Tgi {
            type_id: 0,
            ..rig.tgi()
        };
        reader.animation_rigs.insert(PARENT, (invalid, true));
        assert!(look_target::current(reader, PARENT, head, 0.).is_err());
        reader.animation_rigs.insert(PARENT, (rig.tgi(), true));
        assert_eq!(
            look_target::current(reader, PARENT, head, 0.)?,
            Some(moving.position)
        );
    }
    // Keep the CLIP cursor unchanged. The controller overlay alone should
    // rotate a head attachment. The base pose used for targeting stays stable.
    {
        use crate::saved_native_reader::look_at;
        let id = look_at::create(PARENT, 2, 7);
        ensure!(id >> 24 == 0x46);
        look_at::set_target(id, PARENT);
        look_at::write(id, true, |t| t.target.slot = head);
        ensure!(look_at::enable(id) == 1);
        let handle = sim_models::built_model(mounted.handle(), PARENT)
            .unwrap()
            .frame_handle;
        for _ in 0..10 {
            ensure!(look_at::advance(1. / 30., 1. / 30.));
        }
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            let turns = reader.look_at.rotations(PARENT, handle);
            ensure!(
                !turns.is_empty(),
                "no head motion for the selected look target"
            );
            ensure!(reader
                .look_at
                .rotations(PARENT, handle.wrapping_add(1))
                .is_empty());
            attachment::refresh(reader);
            let before =
                look_target::current(reader, PARENT, head, 0.)?.context("unmodified target")?;
            let moved = reader
                .world
                .world_pose(memory)
                .context("rotated attachment")?;
            ensure!(
                before != moved.position,
                "the attachment reused an unmodified pose"
            );
            let wanted = look_target::with_pose(reader, PARENT, |skeleton, pose| {
                let sampled =
                    skeleton.apply_bone_morphs(pose.local().to_vec(), std::iter::empty())?;
                let applied = crate::sim_frame::pose::apply_joint_overrides(
                    skeleton,
                    sampled,
                    &turns,
                    &reader.look_at.translations(PARENT, handle),
                )?;
                let i = skeleton
                    .slot(table.named_slot(head).unwrap().bone_hash)
                    .context("target joint")?;
                let [x, y, z, _] = applied.world()[i].transpose().to_cols_array_2d();
                Ok(reader
                    .world
                    .world_pose(PARENT)
                    .unwrap()
                    .transform_affine([x, y, z])
                    .map(|r| r[3]))
            })?
            .context("rotated pose")?;
            for (a, b) in wanted.into_iter().zip(moved.position) {
                ensure!((a - b).abs() < 1e-5);
            }
        }
        look_at::stop(id, true);
        look_at::destroy(id);
        for _ in 0..60 {
            ensure!(look_at::advance(1. / 30., 1. / 30.));
        }
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        attachment::refresh(reader);
        let head_location = reader.world.world_pose(memory).unwrap().position;
        let base = look_target::current(reader, PARENT, head, 0.)?.unwrap();
        for (a, b) in base.into_iter().zip(head_location) {
            ensure!((a - b).abs() < 1e-5);
        }
    }
    let mut sprites = HashSet::new();
    let mut ribbons = HashSet::new();
    for _ in 0..300 {
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            attachment::refresh(reader);
            reader
                .particle_scene
                .advance(1. / 60., &reader.world, &mut reader.sounds, &|_| Some(0));
            reader.sounds.render(&mut [[0.; 2]; 800]);
            for &guid in owners.iter().chain([&memory]) {
                ensure!(
                    reader.world.world_pose(guid).is_some(),
                    "missing attached pose on {guid}"
                );
            }
        }
        let (packets, _, incomplete) = particle_frame().context("missing frame")?;
        ensure!(!incomplete);
        for (packet, ..) in packets {
            ensure!(packet.base.attached_to == PARENT);
            let owner = packet.base.base.base.owner;
            if packet.ribbon == 0 {
                sprites.insert(owner);
            } else {
                ribbons.insert(owner);
            }
        }
    }
    ensure!(sprites.contains(&memory));
    for guid in owners {
        ensure!(sprites.contains(&guid) && ribbons.contains(&guid));
    }
    sim_models::forget(PARENT);
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        attachment::refresh(reader);
        assert_eq!(look_target::current(reader, PARENT, head, 0.)?, None);
    }
    ensure!(particle_frame().context("unassembled actor")?.2);
    Ok(())
}
