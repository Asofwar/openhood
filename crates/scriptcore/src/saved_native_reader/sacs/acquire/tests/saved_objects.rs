//! Graphs that play a clip on an object of the save.
use super::props::{resources, CLIP, RIG};
use super::*;
use crate::saved_native_reader::{
    self as reader,
    component_queries::{self, SavedComponents},
    object_clone::Preview,
    sacs,
};
use crate::saved_world_objects::{tests::recorded, AnimationComponent};
use oh_formats::{
    audio_layers::name_hash,
    save_native::sacs::{Action, ClipSource, State},
};

const SIM: u32 = 22;
const TARGET: u32 = 23;
const OBJECT: u64 = HOST + 1;
const REQUEST: &str = "SACS_RequestStateImpl";

/// The components a haunted plant lists: neither Model nor Animation.
const PLANT: &[(u32, u16, &[u8])] = &[
    (0x1a8f_eb14, 1, &[0]),
    (0x2ef1_e401, 0, &[1, 0]),
    (0x50b3_d17c, 8, &[1, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
    (0xc807_312a, 3, &[0; 18]),
    (0x3fc4_0859, 2, &[]),
];

fn active<R>(use_reader: impl FnOnce(&mut Reader) -> R) -> R {
    use_reader(READERS.lock().unwrap().active.as_mut().unwrap())
}

/// Puts a saved object of these components in the place of `OBJECT`.
fn load(components: &[(u32, u16, &[u8])], animation: AnimationComponent) -> Result<()> {
    let mut object = recorded(components)?;
    if object.animation == AnimationComponent::Unknown {
        object.animation = animation;
    }
    active(|reader| {
        let mut host = SavedComponents::created_object(true);
        host.apply_animation_options(true, false);
        reader.components.insert(HOST, host);
        reader.animation_rigs.insert(HOST, (RIG, false));
        reader
            .components
            .insert(OBJECT, SavedComponents::from_saved(&object));
    });
    Ok(())
}

/// A state that plays a clip on the object and on the Sim.
fn haunt(object: u64) -> u32 {
    let mut graph = graph();
    let definitions = Arc::get_mut(&mut graph).unwrap();
    definitions.actors.insert(TARGET);
    let play = |actor| Action::Animate {
        ik: Default::default(),
        actor: Some(actor),
        clip: Some(ClipSource::Key(CLIP)),
        mask: None,
        flags: 1,
        priority: 0,
        blend: [0; 2],
        speed: 1f32.to_bits(),
        links: vec![],
    };
    definitions.transitions = [(
        1,
        State {
            flags: 3,
            overlay: 6,
            successors: vec![],
            roots: vec![1, 2],
            nodes: [(1, play(TARGET)), (2, play(SIM))].into(),
        },
    )]
    .into();
    definitions.states = [1].into();
    let handle = acquire_driver_with(HOST, key(2), -2, |_| Ok(Some(graph)));
    assert_eq!(handle >> 24, u32::from(DRIVER_TAG));
    reader::set_driver_actor(handle, SIM, HOST);
    reader::set_driver_actor(handle, TARGET, object);
    sacs::enter_sacs_state(handle, SIM, 1);
    sacs::update_sacs();
    handle
}

fn playing(object: u64) -> usize {
    active(|reader| {
        reader.components[&object]
            .samples()
            .map_or(0, |samples| samples.len())
    })
}

#[test]
fn a_clip_for_a_saved_object_without_animation_is_skipped() -> Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = mount()?;
    let _resources = resources()?;
    load(PLANT, AnimationComponent::Absent)?;
    let copy = Preview::new(OBJECT).unwrap();
    for object in [OBJECT, copy.guid()] {
        let handle = haunt(object);
        // The clip of the Sim starts all the same.
        assert_eq!(playing(HOST), 1);
        active(|reader| assert!(!reader.components[&object].has_animation_component()));
        release_object(handle, u32::from(DRIVER_TAG));
        super::props::end_clips();
    }
    assert_eq!(reader::stop_all_animation(OBJECT), -8);
    assert!(world.unsupported_calls()?.is_empty());
    drop(copy);
    Ok(())
}

#[test]
fn a_clip_is_refused_while_the_animation_of_the_saved_object_is_unknown() -> Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = mount()?;
    let _resources = resources()?;
    load(PLANT, AnimationComponent::Unknown)?;
    haunt(OBJECT);
    assert_eq!(world.unsupported_calls()?.get(REQUEST), Some(&1));
    Ok(())
}

#[test]
fn a_saved_object_with_animation_but_no_rig_is_not_taken_as_an_actor() -> Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = mount()?;
    let _resources = resources()?;
    let animated = [PLANT, &[(0xee17_c6ad, 7, &[1, 0, 0])]].concat();
    load(&animated, AnimationComponent::Unknown)?;
    let handle = haunt(OBJECT);
    assert_eq!(playing(HOST), 1);
    assert_eq!(
        with_driver(handle, |driver| driver.role_object(TARGET)),
        Some(None)
    );
    assert_eq!(reader::stop_all_animation(OBJECT), 0);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

/// The refusal of the live run: a ghost haunts a plant of the save. `Haunt`
/// plays a clip on the plant, which has no Animation component.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn installed_haunting_plays_on_a_saved_plant() -> Result<()> {
    use anyhow::Context as _;
    extern "system" fn no_xml(_: *const u8, _: usize, _: *const u16) -> *mut c_void {
        std::ptr::null_mut()
    }
    const HAUNTED: u64 = 0x880f_00e0_8440_5470;
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    crate::resources::oh_xml_enable(Some(no_xml));
    let path = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save slot")?;
    let slot = crate::save_slot::IndexedSaveSlot::open(std::path::Path::new(&path))?;
    let bytes = slot.active_world_objects()?;
    let graph = oh_formats::save_objects::parse(&bytes)?;
    let saved = crate::saved_world_objects::parse(slot.active_world(), &graph)?;
    let ghost = saved
        .objects
        .iter()
        .find(|object| object.sim_component && object.sacs)
        .context("no Sim")?
        .guid;
    let listed: std::collections::HashSet<_> = saved
        .objects
        .iter()
        .filter(|object| object.animation == AnimationComponent::Present)
        .map(|object| object.guid)
        .collect();
    let guids: Vec<_> = saved.objects.iter().map(|object| object.guid).collect();
    let _mount = crate::save_resource_scope::mount_saved_world(
        slot.active_world_package(),
        crate::world_name::for_save(&slot).ok(),
        None,
    )?;
    let staged = crate::save_handles::stage_native_world(saved, &slot, &graph)?;
    let (mut present, mut absent, mut unknown) = (0, 0, 0);
    active(|reader| {
        for guid in &guids {
            let components = &reader.components[guid];
            if components.has_animation_component() {
                present += 1;
            } else if components.lacks_animation() {
                absent += 1;
            } else {
                unknown += 1;
            }
            // No saved component is lost.
            assert!(!listed.contains(guid) || components.has_animation_component());
        }
        assert!(reader.lacks_animation(HAUNTED));
    });
    println!(
        "listed {} present {present} absent {absent} unknown {unknown}",
        listed.len()
    );
    assert_eq!(unknown, 0);
    let before = staged.reader.unsupported_calls()?.get(REQUEST).copied();

    let haunt = Tgi {
        type_id: GRAPH_TYPE,
        group: 0,
        instance: crate::clip_ids::name_hash(b"Haunt"),
    };
    assert_eq!(haunt.instance, 0x9bd2_db89_cf92_a7ab);
    let handle = acquire_driver(ghost, haunt, 10_000);
    assert_eq!(handle >> 24, u32::from(DRIVER_TAG));
    let x = name_hash("x");
    reader::set_driver_actor(handle, x, ghost);
    reader::set_driver_actor(handle, name_hash("object"), HAUNTED);
    assert_eq!(
        with_driver(handle, |driver| {
            driver.set_param(name_hash("ObjectType"), name_hash("Generic"));
            driver.role_object(name_hash("object"))
        }),
        Some(Some(HAUNTED))
    );
    sacs::enter_sacs_state(handle, x, name_hash("Enter"));
    sacs::update_sacs();
    assert_eq!(
        sacs::request_state(handle, x, name_hash("HauntLoop"), 0x40, 0, 0, 0),
        0
    );
    let mut played = 0;
    for _ in 0..8 {
        sacs::update_sacs();
        played = played.max(playing(ghost));
        component_queries::playback::advance(10., 10.);
    }
    println!("clips of the ghost {played}");
    assert_ne!(played, 0);
    assert_eq!(playing(HAUNTED), 0);
    assert_eq!(
        staged.reader.unsupported_calls()?.get(REQUEST).copied(),
        before
    );
    Ok(())
}
