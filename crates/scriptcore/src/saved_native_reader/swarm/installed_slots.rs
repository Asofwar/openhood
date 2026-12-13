//! Integration of installed Pet slots with live Swarm graphs, without loading a save.
use super::*;
use crate::saved_native_reader::{
    component_queries::{playback::ROUTE_PRIORITY, SavedComponents},
    SavedNativeReader, TEST_WORLD,
};
use crate::sim_frame::SimSampleV1;
use crate::sim_models;
use oh_dbpf::Tgi;
use oh_formats::types;
use oh_world::native_objects::{
    NativeGroupFrame, NativeObjectState, NativeSpatialComponents, NativeTransform,
};

const PARENT: u64 = 42;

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
    let memory = start(slot("b__DomeTarget_slot")?, "ep4MemoriesUnhappyFx")?;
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
        for (packet, _, _) in packets {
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
        attachment::refresh(readers.active.as_mut().unwrap());
    }
    ensure!(particle_frame().context("unassembled actor")?.2);
    Ok(())
}
