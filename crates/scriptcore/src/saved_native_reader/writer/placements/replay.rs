//! A save of the live world without the managed half of one: every script
//! keeps the record and the task that it was loaded with.

use std::{path::Path, sync::Mutex};

use super::*;
use crate::{
    save_handles::encode_world,
    save_resource_scope::{active_package, changes},
    save_slot::{IndexedSaveSlot, SAVE_OBJECTS_KEY},
    save_stream::memory,
    saved_world_objects::resource_substitutions::player_signatures,
};
use oh_formats::{save_metadata::WORLD_FILE_KEY, save_native::NATIVE_PAYLOAD_KEY, save_objects};

struct Loaded {
    graph: Vec<u8>,
    /// Record and task of each script object, and the record of each group.
    rows: HashMap<u64, (i32, i32)>,
}

static LOADED: Mutex<Option<Loaded>> = Mutex::new(None);

#[allow(unsafe_code)]
extern "system" fn write_loaded(
    _reader: u32,
    _writer: u32,
    stream: u32,
    links: *mut Link,
    count: i32,
    _household: *mut [u64; 2],
) -> i32 {
    let loaded = LOADED.lock().unwrap();
    let loaded = loaded.as_ref().unwrap();
    // SAFETY: the exporter lends its rows for the duration of the call.
    let links = unsafe { std::slice::from_raw_parts_mut(links, count as usize) };
    for link in links {
        let Some(&(record, task)) = loaded.rows.get(&link.guid) else {
            return 0;
        };
        (link.record, link.task) = (record, task);
    }
    i32::from(memory::write(stream, &loaded.graph) == 0)
}

/// The world file of the slot `path` with the objects of the active reader,
/// which was loaded from it, and the resources that changed since.
pub(crate) fn save(path: &Path) -> Result<Vec<u8>> {
    let slot = IndexedSaveSlot::open(path)?;
    let package = slot.active_world();
    let objects = slot.active_world_objects()?.into_owned();
    let saved = saved_world_objects::parse(package, &save_objects::parse(&objects)?)?;
    let groups = saved.groups.iter();
    let groups = groups.map(|group| (group.key.instance, (group.data_record as i32, -1)));
    let scripts = saved.script_bindings();
    let scripts = scripts.map(|s| (s.guid, (s.managed_record as i32, s.task_stack_index)));
    let mut rows: HashMap<_, _> = groups.chain(scripts).collect();
    // An object made since has no script of its own here and takes the record
    // of an object of its product that is gone.
    {
        let readers = READERS.lock().unwrap();
        let world = &readers.active.as_ref().unwrap().world;
        let mut free: Vec<_> = saved
            .objects
            .iter()
            .filter(|object| world.handle_for_guid(object.guid).is_none())
            .filter_map(|object| Some((object.catalog?, object.script?.managed_record as i32)))
            .collect();
        for object in world.iter().filter(|object| object.catalog.is_some()) {
            if rows.contains_key(&object.guid) {
                continue;
            }
            let same = |&(catalog, _): &(Tgi, i32)| Some(catalog) == object.catalog;
            if let Some(at) = free.iter().position(same) {
                rows.insert(object.guid, (free.swap_remove(at).1, -1));
            }
        }
    }
    *LOADED.lock().unwrap() = Some(Loaded {
        graph: objects,
        rows,
    });
    WRITE_GRAPH.get_or_init(|| write_loaded);

    let reader = READERS.lock().unwrap().active.as_ref().unwrap().handle;
    let session = Session::begin(reader, Some(&resource(package, NATIVE_PAYLOAD_KEY)?))?;
    let mut resources = BTreeMap::new();
    let installed = player_signatures()?;
    let (objects, _) = graph(package, installed, reader, &session, &mut resources, false)?;
    resources.insert(NATIVE_PAYLOAD_KEY, session.finish()?);
    resources.insert(SAVE_OBJECTS_KEY, objects);
    resources.insert(
        WORLD_FILE_KEY,
        resource(package, WORLD_FILE_KEY)?.into_owned(),
    );
    let live = active_package()?.context("the slot is not mounted")?;
    let mut changes = changes(&live)?;
    changes.resources.extend(resources);
    encode_world(&live, None, &changes)
}
