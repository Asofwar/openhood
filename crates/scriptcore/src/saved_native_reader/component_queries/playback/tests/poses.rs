//! The pose that the scripts give a Sim after a reset, for every species and
//! age, against the installed packages.

use super::super::super::{has_animation, play_pose, tests::mount};
use super::*;
use crate::saved_native_reader::{READERS, TEST_WORLD};

const ADULT: u32 = 0xa413_5ff7;
const TEEN: u32 = 0xc62c_1b35;
const CHILD: u32 = 0xfff7_5a95;
const TODDLER: u32 = 0x9f42_02b7;
const PUPPY: u32 = 0x4356_95e1;
const CAT: u32 = 0x2410_db06;
const KITTEN: u32 = 0x76ec_bd50;
const HORSE: u32 = 0x17e2_30a1;
const FOAL: u32 = 0x85b7_e893;
const RACCOON: u32 = 0xcbaf_d7fd;
const DEER: u32 = 0x940e_366e;
/// Prefix and age that the scripts use for each pet.
const PETS: [(&str, u32); 9] = [
    ("ad", 0x260a_22b4),
    ("cd", PUPPY),
    ("al", 0x126d_9995),
    // The game knows no such prefix, so it stays in the hashed name.
    ("cl", PUPPY),
    ("ac", CAT),
    ("cc", KITTEN),
    ("ah", HORSE),
    ("ch", FOAL),
    ("ac", RACCOON),
];
const PETS_GROUP: u32 = 9 << 27;

fn clip(name: &str, age: u32, group: u32) -> Tgi {
    Tgi {
        type_id: oh_formats::types::CLIP,
        group,
        instance: crate::clip_ids::clip_instance_for_ages(name, age, 0).unwrap(),
    }
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_BOOT_SCRATCH"]
fn installed_poses_after_a_reset_are_missing_only_for_some_pets() -> anyhow::Result<()> {
    crate::resources::player_vfs()?;
    let _serial = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut poses = vec![
        ("a_idle_neutral_loop_1".to_owned(), ADULT, 0),
        ("c_idle_neutral_loop_1".to_owned(), CHILD, 0),
        ("p_idle_neutral_loop_1".to_owned(), TODDLER, 0),
        ("a2o_swim_idle_x".to_owned(), ADULT, 0),
        ("t2o_swim_idle_x".to_owned(), TEEN, 0),
        ("c2o_swim_idle_x".to_owned(), CHILD, 0),
        (
            "a_mermaid_idleSurface_breathe_x".to_owned(),
            ADULT,
            18 << 27,
        ),
        ("t_mermaid_idleSurface_breathe_x".to_owned(), TEEN, 18 << 27),
        ("a_hoverboard_idle01_x".to_owned(), ADULT, 20 << 27),
        ("c_hoverboard_idle01_x".to_owned(), CHILD, 20 << 27),
        ("ab_breathe1_x".to_owned(), DEER, PETS_GROUP),
    ];
    for (prefix, age) in PETS {
        for pose in ["_idle_stand_breathe_x", "2o_pool_swim_idle_x"] {
            poses.push((format!("{prefix}{pose}"), age, PETS_GROUP));
        }
    }
    let mut absent = Vec::new();
    for (name, age, group) in poses {
        let key = clip(&name, age, group);
        if crate::object_factory::saved_or_catalog(key)?.is_none() {
            absent.push((name, age));
        }
    }
    let expected = [
        ("cd2o_pool_swim_idle_x", PUPPY),
        ("cl_idle_stand_breathe_x", PUPPY),
        ("cl2o_pool_swim_idle_x", PUPPY),
        ("ac2o_pool_swim_idle_x", CAT),
        ("cc2o_pool_swim_idle_x", KITTEN),
        ("ah2o_pool_swim_idle_x", HORSE),
        ("ch2o_pool_swim_idle_x", FOAL),
        ("ac_idle_stand_breathe_x", RACCOON),
        ("ac2o_pool_swim_idle_x", RACCOON),
    ];
    let absent: Vec<_> = absent.iter().map(|(n, age)| (n.as_str(), *age)).collect();
    assert_eq!(absent, expected);
    // The key of the reported session.
    assert_eq!(
        clip("cl_idle_stand_breathe_x", PUPPY, PETS_GROUP).instance,
        0xb591_007a_9e8e_56cf
    );
    Ok(())
}

/// The same request for the small puppy through the native call: the look-at
/// of the next step finds no pose to fail on.
#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_BOOT_SCRATCH"]
fn installed_small_puppy_has_no_pose_after_a_reset() -> anyhow::Result<()> {
    const PET: u64 = 0xF000_0000_0000_8B70;
    crate::resources::player_vfs()?;
    let _serial = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mounted = mount([PET])?;
    let sim = SavedComponents::created_sim(key(12), true);
    let mut readers = READERS.lock().unwrap();
    let components = &mut readers.active.as_mut().unwrap().components;
    components.insert(PET, sim);
    drop(readers);
    let samples = || {
        let readers = READERS.lock().unwrap();
        let components = &readers.active.as_ref().unwrap().components;
        components[&PET].samples().unwrap()
    };
    let pose = |prefix: &str| {
        let name = format!("{prefix}_idle_stand_breathe_x");
        play_pose(PET, 10_000, key_bytes(Some(clip(&name, PUPPY, PETS_GROUP))));
    };
    pose("cd");
    assert_eq!((has_animation(PET, 10_000), samples().len()), (1, 1));
    pose("cl");
    assert_eq!((has_animation(PET, 10_000), samples().len()), (0, 0));
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// A clip that starts again answers as the first time, in a part of the time.
#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_BOOT_SCRATCH"]
fn installed_clips_start_again_with_the_same_answers() -> anyhow::Result<()> {
    let vfs = crate::resources::player_vfs()?;
    let clips = vfs.iter_type(oh_formats::types::CLIP);
    let keys: Vec<Tgi> = clips.step_by(97).take(300).map(|clip| clip.tgi()).collect();
    assert!(!keys.is_empty());
    let mut rounds = Vec::new();
    for _ in 0..3 {
        let begin = std::time::Instant::now();
        let actors: Vec<_> = keys
            .iter()
            .map(|&key| Actor::load(key, 1., false).map_err(|error| error.to_string()))
            .collect();
        eprintln!("CLIPS {} in {:?}", keys.len(), begin.elapsed());
        rounds.push(format!("{actors:?}"));
    }
    assert!(rounds[0] == rounds[1] && rounds[1] == rounds[2]);
    for &key in &keys {
        let kept = crate::object_factory::clip_file(key)?;
        let read = crate::object_factory::catalog_resource(key)?;
        assert!(
            kept.as_deref().map(|clip| &**clip) == read.as_deref(),
            "{key}"
        );
    }
    let sum = oh_formats::audio_layers::name_hash(&rounds[0]);
    eprintln!("CLIPS sum {sum:08X} of {} bytes", rounds[0].len());
    Ok(())
}
