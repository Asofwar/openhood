use std::{
    ffi::c_void,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex, PoisonError,
    },
};

use anyhow::Result;
use oh_assets::{character_assembly, AssetServer};
use oh_dbpf::{Package, Tgi};
use oh_vfs::{Source, Vfs};

use super::super::{abort_delayed_model_swap, key_bytes, outfit, tests::mount, SavedComponents};
use super::{complete, set, swap, SavedSim, READERS};
use crate::{saved_native_reader::TEST_WORLD, sim_models};

static DONE: Mutex<Vec<(usize, u64, i32)>> = Mutex::new(Vec::new());
static COMPLETE: AtomicBool = AtomicBool::new(false);

extern "system" fn retain(_: *mut c_void) -> usize {
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

extern "system" fn finish(token: usize, guid: u64, invoke: i32) -> i32 {
    DONE.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((token, guid, invoke));
    if invoke != 0 && COMPLETE.load(Ordering::Relaxed) {
        complete(guid);
    }
    1
}

fn notices() -> Vec<(usize, u64, i32)> {
    std::mem::take(&mut *DONE.lock().unwrap())
}

#[test]
fn sim_outfit_replacement_owns_its_result_and_notifies_on_the_simulator() -> Result<()> {
    let _world = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _models = sim_models::SERIAL
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let register = swap::callbacks::oh_cas_enable_swaps;
    assert_eq!(register(None, Some(finish)), 0);
    assert_eq!(register(Some(retain), Some(finish)), 1);
    let mut delegate = 0_u8;
    let ready = std::ptr::from_mut(&mut delegate).cast();

    // Two real assembly requests with isolated synthetic SIMO, CASP and GEOM.
    let guid = 0x2_0000_0057;
    let initial = Tgi {
        type_id: oh_formats::types::SIMO,
        group: 2,
        instance: 3,
    };
    let next = Tgi {
        instance: 4,
        ..initial
    };
    let key = key_bytes(Some(next));
    let root = tempfile::tempdir()?;
    let file = root.path().join("parts.package");
    std::fs::write(&file, sim_models::tests::outfit_package(initial)?)?;
    let vfs = Vfs::with_cache(vec![Source::new(file, 0)], &root.path().join("idx"))?;
    let mut server = AssetServer::new(vfs, 1, 1 << 20)?;
    character_assembly::register(&mut server)?;
    let package = Package::from_bytes(sim_models::tests::outfit_package(next)?)?;
    let _overlay = crate::save_resource_scope::mount_saved_world(Arc::new(package), None, None)?;
    let reader = mount([guid])?;
    let owner = reader.handle();
    let jobs = sim_models::begin(owner, [guid]);
    let original = SavedComponents::created_sim(initial, true);
    READERS
        .lock()
        .unwrap()
        .active
        .as_mut()
        .unwrap()
        .components
        .insert(guid, original.clone());
    let saved = SavedSim {
        guid,
        outfit: Some(initial),
        bytes: None,
    };
    assert_eq!(sim_models::assemble(&server, owner, &[saved]).built, 1);
    let model = || sim_models::built_model(owner, guid).unwrap();
    let active = model();

    set(key, guid, ready);
    let cancelled = jobs.try_recv()?;
    abort_delayed_model_swap(guid);
    set(key, guid, ready);
    let replaced = jobs.try_recv()?;
    set(key, guid, ready);
    swap::build(cancelled, Some(&server));
    swap::build(replaced, Some(&server));
    swap::advance();
    assert_eq!(notices(), [(1, 0, 0), (2, 0, 0)]);
    assert!(Arc::ptr_eq(&active, &model()));

    swap::build(jobs.try_recv()?, Some(&server));
    assert!(notices().is_empty());
    assert_eq!(outfit(guid), key_bytes(Some(initial)));
    assert!(Arc::ptr_eq(&active, &model()));
    COMPLETE.store(true, Ordering::Relaxed);
    swap::advance();
    COMPLETE.store(false, Ordering::Relaxed);
    swap::advance();
    assert_eq!(notices(), [(3, guid, 1)]);
    assert_eq!(outfit(guid), key);
    let completed = model();
    assert_ne!(active.frame_handle, completed.frame_handle);
    assert_eq!(completed.character.outfit_key, next);
    assert_eq!(
        READERS.lock().unwrap().active.as_ref().unwrap().components[&guid].animation,
        original.animation
    );

    // Failure to open a resource still signals readiness, with no assignment.
    set([0; 16], guid, ready);
    swap::advance();
    assert_eq!(notices(), [(4, guid, 1)]);
    assert_eq!(outfit(guid), key);
    assert!(jobs.try_recv().is_err());

    // A null secondary key is copied even if the scene has nothing to promote.
    complete(guid);
    assert_eq!(outfit(guid), [0; 16]);
    assert!(Arc::ptr_eq(&completed, &model()));
    set(key, guid, std::ptr::null_mut());
    assert_eq!(outfit(guid), key);
    assert!(Arc::ptr_eq(&completed, &model()));
    swap::build(jobs.try_recv()?, Some(&server));
    swap::advance();
    assert_ne!(model().frame_handle, completed.frame_handle);
    assert!(notices().is_empty());

    // Early completion commits the key and lets the outstanding worker finish.
    let before = model();
    set(key, guid, ready);
    complete(guid);
    abort_delayed_model_swap(guid);
    assert!(Arc::ptr_eq(&before, &model()));
    swap::build(jobs.try_recv()?, Some(&server));
    swap::advance();
    assert_eq!(notices(), [(5, guid, 1)]);
    assert_ne!(before.frame_handle, model().frame_handle);

    set(key, guid, ready);
    sim_models::forget(guid);
    swap::build(jobs.try_recv()?, Some(&server));
    swap::advance();
    assert_eq!(notices(), [(6, 0, 0)]);
    assert!(sim_models::built_model(owner, guid).is_none());
    set(key, guid, ready);
    assert!(reader.unsupported_calls()?.is_empty());
    drop(reader);
    assert_eq!(notices(), [(7, 0, 0)]);
    Ok(())
}

/// A script creates a Sim whose outfit is gone, then puts on an outfit
/// that exists. The failed first request must not keep the Sim unseen.
fn dress_a_sim_without_a_model(
    server: &AssetServer,
    world: Package,
    absent: Tgi,
    next: Tgi,
) -> Result<()> {
    let _overlay = crate::save_resource_scope::mount_saved_world(Arc::new(world), None, None)?;
    let guid = 0x2_0000_0058;
    let reader = mount([guid])?;
    let owner = reader.handle();
    let jobs = sim_models::begin(owner, []);
    READERS
        .lock()
        .unwrap()
        .active
        .as_mut()
        .unwrap()
        .components
        .insert(guid, SavedComponents::created_sim(absent, true));
    sim_models::add(
        owner,
        SavedSim {
            guid,
            outfit: Some(absent),
            bytes: None,
        },
    )?;
    // The script does not wait for the first request before it dresses the Sim.
    set(key_bytes(Some(next)), guid, std::ptr::null_mut());
    assert_eq!(outfit(guid), key_bytes(Some(next)));

    let first = jobs.try_recv()?.sim;
    assert_eq!(sim_models::assemble(server, owner, &[first]).failed, 1);
    assert!(sim_models::built_model(owner, guid).is_none());
    swap::build(jobs.try_recv()?, Some(server));
    swap::advance();
    let model = sim_models::built_model(owner, guid).expect("the outfit the script put on");
    assert_eq!(model.character.outfit_key, next);
    assert!(!swap::service_pending());
    assert!(jobs.try_recv().is_err());
    assert!(reader.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn an_outfit_put_on_after_an_absent_one_gives_the_sim_a_model() -> Result<()> {
    let _world = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _models = sim_models::SERIAL
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let next = Tgi {
        type_id: oh_formats::types::SIMO,
        group: 2,
        instance: 4,
    };
    let absent = Tgi {
        instance: 3,
        ..next
    };
    let package = sim_models::tests::outfit_package(next)?;
    let root = tempfile::tempdir()?;
    let file = root.path().join("parts.package");
    std::fs::write(&file, &package)?;
    let vfs = Vfs::with_cache(vec![Source::new(file, 0)], &root.path().join("idx"))?;
    let mut server = AssetServer::new(vfs, 1, 1 << 20)?;
    character_assembly::register(&mut server)?;
    dress_a_sim_without_a_model(&server, Package::from_bytes(package)?, absent, next)
}

/// The tattoo artist of the P01 save. Her description names a default outfit
/// that the save does not hold, and her everyday outfit is another one.
#[test]
#[ignore = "requires OPENHOOD_TEST_SAVE_WORLD pointing to the Aurora Skies P01 save and OPENHOOD_GAME_DIR"]
fn installed_role_sim_with_a_stale_default_outfit_gets_her_everyday_model() -> Result<()> {
    let _world = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _models = sim_models::SERIAL
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let file = std::env::var_os("OPENHOOD_TEST_SAVE_WORLD").expect("save");
    let mut server = AssetServer::new(crate::resources::open_player_vfs()?, 1, 256 << 20)?;
    character_assembly::register(&mut server)?;
    let key = |instance| Tgi {
        type_id: oh_formats::types::SIMO,
        group: 0,
        instance,
    };
    dress_a_sim_without_a_model(
        &server,
        Package::open(std::path::PathBuf::from(file))?,
        key(0x132D_22D8_FA34_CADA),
        key(0xC149_1051_0690_F4A1),
    )
}
