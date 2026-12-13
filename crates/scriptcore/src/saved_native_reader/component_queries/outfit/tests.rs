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
