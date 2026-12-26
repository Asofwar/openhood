//! What `PostLoad` asks first of every script object of a saved town.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result};
use oh_dbpf::Tgi;

use super::{mount_p01, save_objects, IndexedSaveSlot};
use crate::saved_native_reader::{self as reader, component_queries, footprints, map_tag};
use crate::saved_world_objects;
use crate::slots::{self, SlotCategory};

/// A Sim of any age takes the plain position of a slot.
const ANY_AGE: u32 = 0;

/// The objects behind one answer, by class.
type Found = BTreeMap<String, BTreeMap<String, Vec<u64>>>;

/// Reads the words of a list, which their count precedes.
#[allow(unsafe_code)]
fn words(list: *mut std::ffi::c_void) -> Vec<u32> {
    if list.is_null() {
        return Vec::new();
    }
    let list = list.cast::<u32>();
    // SAFETY: the host wrote the count and that many words after it.
    unsafe {
        let count = list.read_unaligned() as usize;
        (1..=count).map(|i| list.add(i).read_unaligned()).collect()
    }
}

/// Asks for the slots of an object and for each of them. Returns their number.
fn ask_slots(guid: u64) -> usize {
    let lists = [SlotCategory::Routing, SlotCategory::Containment]
        .map(|category| words(slots::slot_names(guid, category)));
    for &name in lists.iter().flatten() {
        slots::slot_position(guid, name, ANY_AGE, 0);
        slots::slot_matrix(guid, name);
        reader::slot_enabled(guid, name);
        component_queries::contained_object(guid, name);
    }
    lists.iter().map(Vec::len).sum()
}

/// Plants, spawners, vehicles and Sims ask about the ground they stand on.
/// A greenhouse takes longest, so one object per square of 8 m asks for it.
fn ask_ground(guid: u64, squares: &mut BTreeSet<[i32; 2]>) {
    let position @ [x, _, z] = reader::object_position(guid);
    let mut lot = [0; 12];
    let out = lot.as_mut_ptr().cast();
    component_queries::lot_location(position, out, 2);
    component_queries::lot_location_at_floor(position, out, 2);
    reader::is_position_outside(position);
    reader::room_at_position(position, 2);
    reader::terrain_height(x, z, false);
    reader::terrain_type(x, z, 0);
    reader::rooms::terrain_surface::index(x, z, 0);
    if squares.insert([x, z].map(|at| (at / 8.) as i32)) {
        reader::is_pos_inside_greenhouse(position);
    }
}

/// `OPENHOOD_BOOT_SAVE` may name any town. A refusal here stops the session
/// at that object, before any later one is asked.
#[test]
#[ignore = "requires a saved town in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn every_script_object_answers_what_loading_asks_first() -> Result<()> {
    let path = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save slot")?;
    let slot = IndexedSaveSlot::open(std::path::Path::new(&path))?;
    let bytes = slot.active_world_objects()?;
    let graph = save_objects::parse(&bytes)?;
    let objects: Vec<_> = saved_world_objects::parse(slot.active_world(), &graph)?
        .objects
        .iter()
        .filter_map(|object| {
            let record = object.script?.managed_record as usize;
            let class = graph.classes().nth(graph.typed_record(record)?.0)?;
            let class = class.plain_name().unwrap_or("generic");
            Some((object.guid, class.to_owned()))
        })
        .collect();
    let _mounted = mount_p01()?;
    reader::take_refusals();

    let (mut refused, mut without_product) = (Found::new(), Found::new());
    let mut squares = BTreeSet::new();
    let (mut slots_read, mut areas, mut products) = (0, 0, 0);
    for (guid, class) in &objects {
        let guid = *guid;
        let note = |found: &mut Found, what: &str| {
            let classes = found.entry(what.to_owned()).or_default();
            classes.entry(class.clone()).or_default().push(guid);
        };
        if reader::object_location(guid).is_none() {
            note(&mut refused, "no location");
        }
        if reader::object_is_valid(guid) == 0 {
            note(&mut refused, "not valid");
        }
        reader::object_lot_id(guid);
        reader::object_level(guid);
        reader::object_room_id(guid);
        reader::object_position(guid);
        reader::object_forward(guid);
        reader::object_transform(guid);
        reader::object_height_above_floor(guid);
        reader::object_hidden_flags(guid);
        reader::parent_id(guid);
        reader::set_light_dimmer(guid, reader::light_dimmer(guid));
        map_tag::object_box(guid);
        reader::wall_placement::mode(guid);
        reader::wall_placement::elevation(guid);
        component_queries::outfit(guid);
        ask_ground(guid, &mut squares);
        slots_read += ask_slots(guid);
        for name in words(footprints::contains::names(guid)) {
            footprints::is_enabled(guid, name);
            footprints::extents(guid, name);
            areas += 1;
        }
        let key = reader::object_resource_key(guid);
        let word = |at: usize| u32::from_le_bytes(key[at..at + 4].try_into().unwrap());
        let key = Tgi {
            type_id: word(0),
            group: word(4),
            instance: u64::from_le_bytes(key[8..].try_into().unwrap()),
        };
        if key.type_id != 0 {
            products += 1;
            if crate::catalog_products::get(20, key.instance, key.group, key.type_id) == 0 {
                note(&mut without_product, &format!("no product {key}"));
            }
        }
        for (entry, _) in reader::take_refusals() {
            note(&mut refused, entry);
        }
    }

    eprintln!(
        "{} script objects, {slots_read} slots, {areas} areas, {products} products",
        objects.len()
    );
    for (what, classes) in without_product.iter().chain(&refused) {
        for (class, guids) in classes {
            eprintln!("{what}: {class} {}, {:016X}", guids.len(), guids[0]);
        }
    }
    if std::env::var_os("OPENHOOD_QUERY_TRACE").is_some() {
        let mut classes = BTreeMap::<_, u32>::new();
        for (_, class) in &objects {
            *classes.entry(class).or_default() += 1;
        }
        eprintln!("CLASSES {classes:?}");
    }
    assert!([slots_read, areas, products]
        .iter()
        .all(|&count| count > 1000));
    let stopped: BTreeSet<_> = refused
        .values()
        .flat_map(|c| c.values().flatten())
        .collect();
    assert!(stopped.is_empty(), "{} objects refused", stopped.len());
    Ok(())
}

/// The rig an outfit names by its age and species is the one that the
/// installed species table selects, and the Animation component has one too.
#[test]
#[ignore = "requires a saved town in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn every_saved_sim_finds_its_rig() -> Result<()> {
    let path = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save slot")?;
    let slot = IndexedSaveSlot::open(std::path::Path::new(&path))?;
    let bytes = slot.active_world_objects()?;
    let graph = save_objects::parse(&bytes)?;
    let world = saved_world_objects::parse(slot.active_world(), &graph)?;
    let _mounted = mount_p01()?;
    let vfs = crate::resources::player_vfs()?;
    let installed = |key: &Tgi| vfs.find(key).is_some();
    let (mut sims, mut wrong) = (0, Vec::new());
    for object in world.objects.iter().filter(|object| object.sim_component) {
        let saved =
            crate::sim_models::saved_sims(slot.active_world(), [(object.guid, object.sim_outfit)]);
        let key = object.sim_outfit.context("no outfit")?;
        let bytes = match &saved[0].bytes {
            Some(bytes) => bytes.clone(),
            None => {
                let row = vfs.get(&key).context("no outfit resource")?;
                vfs.read(&row)?.into_owned()
            }
        };
        let outfit = oh_formats::sim_presets::parse_simo(&bytes)?;
        let look = &outfit.appearance;
        let flags = look.age | look.species.unwrap_or_default();
        let table = crate::resources::outfit_rig(flags);
        let named = oh_assets::game_character::from_outfit(vfs, key, outfit)?.rig_key();
        sims += 1;
        if named != table
            || !named.as_ref().is_some_and(installed)
            || !object.animation_rig.as_ref().is_some_and(installed)
        {
            eprintln!("{:016X} {flags:X}: {named:?}, {table:?}", object.guid);
            wrong.push(object.guid);
        }
    }
    assert!(sims > 0);
    assert!(wrong.is_empty(), "{} of {sims} Sims", wrong.len());
    // Young pets of the kinds that this town may lack.
    for flags in [0x204, 0x304, 0x404, 0x504] {
        eprintln!("{flags:X} {:?}", crate::resources::outfit_rig(flags));
    }
    Ok(())
}

/// The contours that the game drew are the ones the ground of the lot gives.
#[test]
#[ignore = "requires a saved town in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn saved_ground_contours_follow_from_the_lot() -> Result<()> {
    let _mounted = mount_p01()?;
    let (lots, alike, others) = reader::rooms::terrain_surface::field::compare()?;
    let different: usize = others.values().sum();
    eprintln!("{lots} lots, {alike} parts alike, {different} not: {others:#?}");
    assert!(alike > 100_000);
    assert!(different * 1000 < alike, "{different} of {alike}");
    Ok(())
}

/// So are their outlines, one by one and in the same order.
#[test]
#[ignore = "requires a saved town in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn saved_ground_outlines_follow_from_the_lot() -> Result<()> {
    let _mounted = mount_p01()?;
    let (lots, alike, others) = reader::rooms::terrain_surface::field::compare_outlines()?;
    eprintln!("{lots} lots, {alike} alike: {others:#?}");
    assert!(lots > 10);
    assert!(others.len() * 4 < lots, "{} of {lots}", others.len());
    Ok(())
}

/// The camera may bring any lot into focus.
#[test]
#[ignore = "requires a saved town in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn every_saved_lot_takes_the_focus() -> Result<()> {
    let _mounted = mount_p01()?;
    let (lots, drawn) = reader::lot_focus::visit_all()?;
    eprintln!("{lots} lots, {drawn} drawn");
    assert!(lots > 10);
    let refused = reader::take_refusals();
    assert!(refused.is_empty(), "{refused:?}");
    Ok(())
}
