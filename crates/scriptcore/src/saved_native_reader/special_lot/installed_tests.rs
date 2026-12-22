//! `Lot.EnsureLotObjects` on the installed save: a mailbox and a trash can
//! made by the object factory, with the areas and boxes of their models.

use super::find_location;
use crate::{
    object_factory::{self, test_proxies},
    resources,
    saved_native_reader::{
        self as reader,
        component_queries::{lot_kind, LotKindQuery},
        footprints::ObjectFootprint,
        lot_state, map_tag,
        placement::REFUSED,
        placement_pqi, READERS, TEST_WORLD,
    },
};
use anyhow::{Context, Result};
use oh_dbpf::Tgi;
use oh_formats::types;
use std::collections::BTreeMap;

const RESIDENTIAL: u32 = 0;

/// Creates the object like `GlobalFunctions.CreateObjectOutOfWorld`.
fn create(name: &str) -> Result<u64> {
    let instance = resources::guid_by_name(Some(name));
    let key = Tgi {
        type_id: types::OBJD,
        group: 0,
        instance,
    };
    let guid = object_factory::create_pinned(key, &[]);
    anyhow::ensure!(instance != 0 && guid != 0, "{name} was not created");
    Ok(guid)
}

/// The number of enabled placement areas and the box of the model.
fn shape(object: u64) -> Result<(usize, [[f32; 3]; 2])> {
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    let Some(ObjectFootprint::Created(keys, _)) = reader.footprints.get(&object) else {
        anyhow::bail!("no created footprint");
    };
    let areas = crate::footprints::load_created(*keys)?.context("no areas")?;
    let handle = reader.world.handle_for_guid(object).context("no object")?;
    let state = reader.world.get(handle).context("no object")?;
    let bounds = map_tag::local_bounds(reader, state)?;
    Ok((areas.active_placement_shapes().len(), bounds))
}

/// The answer of the test of one pose, which knows nothing of this search.
#[allow(unsafe_code)]
fn stands(object: u64, position: [f32; 3], rotation: [f32; 4]) -> i8 {
    // SAFETY: both arrays live through the call.
    unsafe {
        placement_pqi::test(
            object,
            0,
            std::ptr::null(),
            position.as_ptr().cast(),
            rotation.as_ptr().cast(),
        )
    }
}

#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_lot_turned_residential_gets_a_mailbox_and_a_trash_can() -> Result<()> {
    extern "system" fn no_xml(_: *const u8, _: usize, _: *const u16) -> *mut std::ffi::c_void {
        std::ptr::null_mut()
    }
    extern "system" fn made(_: u64, _: *const u8, _: usize) -> i32 {
        1
    }
    extern "system" fn removed(_: u64) -> i32 {
        1
    }
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    resources::oh_xml_enable(Some(no_xml));
    let _proxies = test_proxies::bind(made, removed);
    let path = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save slot")?;
    let slot = crate::save_slot::IndexedSaveSlot::open(std::path::Path::new(&path))?;
    let bytes = slot.active_world_objects()?;
    let graph = oh_formats::save_objects::parse(&bytes)?;
    let saved = crate::saved_world_objects::parse(slot.active_world(), &graph)?;
    let lots = saved.lot_added.clone();
    let identity = crate::world_name::for_save(&slot).ok();
    let _mount =
        crate::save_resource_scope::mount_saved_world(slot.active_world_package(), identity, None)?;
    let staged = crate::save_handles::stage_native_world(saved, &slot, &graph)?;
    staged
        .reader
        .initialize_grid(slot.active_world(), identity)?;

    let mut answers = BTreeMap::<String, usize>::new();
    for &lot in &lots {
        let kind = ["residential", "community"][lot_kind(lot, LotKindQuery::Class) as usize];
        lot_state::set_class(lot, RESIDENTIAL);
        let mut near = 0;
        for name in ["MailboxColonial", "TrashcanOutdoor"] {
            let object = create(name)?;
            let (areas, [low, high]) = shape(object)?;
            assert!(areas > 0, "{name}");
            assert!(high[0] - low[0] < 0.9 && high[1] - low[1] > 0.5, "{name}");
            REFUSED.with(|refused| refused.borrow_mut().take());
            let answer = match find_location(object, near, lot) {
                Some((position, rotation)) => {
                    assert_eq!(stands(object, position, rotation), 1, "{name} {lot:016X}");
                    let [_, sin, _, cos] = rotation;
                    let facing = [2. * sin * cos, 0., 1. - 2. * sin * sin];
                    reader::set_object_position(object, position);
                    reader::motion::set_object_forward(object, facing);
                    reader::add_object_to_manager(object);
                    reader::add_object_to_scene(object);
                    near = object;
                    "placed".into()
                }
                None => REFUSED
                    .with(|refused| refused.borrow_mut().take())
                    .unwrap_or_else(|| "false".into()),
            };
            println!("{kind} {name} lot={lot:016X} {answer}");
            *answers
                .entry(format!("{kind} {name} {answer}"))
                .or_default() += 1;
        }
    }
    println!("{answers:?}");
    // A Sim beside the place is not decided yet: the search names it and
    // does not guess. A low upper floor over the place has an answer.
    let total = |end: &str| -> usize {
        let of = |(name, count): (&String, &usize)| name.ends_with(end).then_some(*count);
        answers.iter().filter_map(of).sum()
    };
    let counts = ["placed", "area_sim", "area_clearance"].map(total);
    assert_eq!(counts, [164, 4, 0]);
    assert_eq!(lots.len(), 84);
    Ok(())
}
