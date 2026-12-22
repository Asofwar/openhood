//! Both acquisition imports create a fresh driver. Only a cold yielding
//! request releases the worker permit and passes its result to CallbackObject.

use std::sync::Arc;
#[cfg(native_stubs)]
use std::{borrow::Cow, ffi::c_void, sync::OnceLock};

use anyhow::Result;
use oh_dbpf::Tgi;
use oh_formats::save_native::sacs::{GraphDefinitions, GRAPH_TYPE};

use super::{unsupported, Reader, SavedDriver, READERS};
use crate::saved_native_reader::{release_object, Readers, DRIVER_TAG, READER_SLOT_MASK};

const LOAD_FAILURE: u32 = (-7_i32) as u32;
const MISSING_SACS: u32 = (-8_i32) as u32;
const UNAVAILABLE: u32 = (-9_i32) as u32;
const INTERRUPTED: u32 = (-10_i32) as u32;
const VIA_CALLBACK: u32 = (-11_i32) as u32;
const NULL_RESULT: u32 = (-13_i32) as u32;
const YIELDING: &str = "SACS_AcquireDriverImpl";
const DIRECT: &str = "SACS_AcquireDriverNoYieldImpl";

type Graph = Result<Option<Arc<GraphDefinitions>>>;

#[cfg(native_stubs)]
type Sink = extern "system" fn(*mut c_void, u64, u32) -> i32;
#[cfg(native_stubs)]
static SINK: OnceLock<Sink> = OnceLock::new();

#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_sacs_enable_acquisition(sink: Option<Sink>) -> i32 {
    i32::from(sink.is_some_and(|sink| SINK.set(sink).is_ok()))
}

#[cfg(native_stubs)]
fn load(key: Tgi) -> Graph {
    if key.type_id != GRAPH_TYPE {
        return Ok(None);
    }
    read_graph(key, crate::resources::find_installed_resource(key))
}

/// A graph whose stream or container is damaged is not loaded, like one that
/// no package has. A sound container whose definitions cannot be read stays
/// an error: the original may well read it.
#[cfg(native_stubs)]
fn read_graph(key: Tgi, stored: anyhow::Result<Option<Cow<'_, [u8]>>>) -> Graph {
    let readable = stored.and_then(|bytes| {
        if let Some(bytes) = &bytes {
            oh_formats::rcol::parse(bytes)?;
        }
        Ok(bytes)
    });
    let bytes = match readable {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Ok(None),
        Err(error) => {
            eprintln!("SACS_GRAPH_UNREADABLE key={key} error={error:#}");
            return Ok(None);
        }
    };
    Ok(Some(Arc::new(
        oh_formats::save_native::sacs::parse_graph_definitions(&bytes)?,
    )))
}

#[cfg(native_stubs)]
pub(crate) fn acquire_driver(host: u64, key: Tgi, priority: i32) -> u32 {
    acquire_driver_with(host, key, priority, load)
}

#[cfg(native_stubs)]
pub(crate) fn yielding(host: u64, key: Tgi, priority: i32, callback: *mut c_void) -> u32 {
    let caller = crate::tasks::oh_task_current();
    acquire(
        host,
        key,
        priority,
        |key| crate::tasks::external(|| load(key)),
        Some(|result| {
            // This is the original P/Invoke call on the resumed thread.
            // No reference to the borrowed callable wrapper escapes the call.
            if callback.is_null() {
                return 0;
            }
            SINK.get().map_or(0, |sink| sink(callback, caller, result))
        }),
    )
}

pub(in crate::saved_native_reader) fn acquire_driver_with(
    host: u64,
    key: Tgi,
    priority: i32,
    load_graph: impl FnOnce(Tgi) -> Graph,
) -> u32 {
    acquire(
        host,
        key,
        priority,
        |key| Some(load_graph(key)),
        None::<fn(u32) -> i32>,
    )
}

fn check_host(reader: &Reader, host: u64) -> Result<(), u32> {
    let object = reader
        .world
        .handle_for_guid(host)
        .and_then(|id| reader.world.get(id))
        .ok_or(UNAVAILABLE)?;
    if !object.sacs {
        return Err(MISSING_SACS);
    }
    Ok(())
}

fn acquire(
    host: u64,
    key: Tgi,
    priority: i32,
    load_graph: impl FnOnce(Tgi) -> Option<Graph>,
    mut notify: Option<impl FnOnce(u32) -> i32>,
) -> u32 {
    #[cfg(native_stubs)]
    crate::saved_native_reader::meteor_trace::graph(host, key);
    let (world, cached) = {
        let Ok(readers) = READERS.lock() else {
            return 0;
        };
        let Some(reader) = readers.active.as_ref() else {
            return UNAVAILABLE;
        };
        if let Err(code) = check_host(reader, host) {
            return code;
        }
        (reader.handle, reader.runtime_graphs.get(&key).cloned())
    };
    let graph = if let Some(graph) = cached {
        notify = None;
        Ok(Some(graph))
    } else {
        if key.type_id != GRAPH_TYPE && notify.is_none() {
            return UNAVAILABLE;
        }
        let Some(graph) = load_graph(key) else {
            return INTERRUPTED;
        };
        graph
    };
    let result = install(world, host, key, priority, graph, notify.is_some());
    let Some(notify) = notify else {
        return result;
    };
    let status = notify(result);
    if status == 1 {
        return VIA_CALLBACK;
    }
    release_object(result, u32::from(DRIVER_TAG));
    if crate::callback::ran(status) {
        return NULL_RESULT;
    }
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers
            .active
            .as_mut()
            .filter(|reader| reader.handle == world)
        {
            unsupported(reader, YIELDING);
        }
    }
    NULL_RESULT
}

fn install(world: u32, host: u64, key: Tgi, priority: i32, graph: Graph, yielding: bool) -> u32 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Readers {
        active,
        last_object_slot,
        ..
    } = &mut *readers;
    let Some(reader) = active.as_mut().filter(|reader| reader.handle == world) else {
        return UNAVAILABLE;
    };
    let graph = match graph {
        Ok(Some(graph)) => graph,
        missing => {
            if missing.is_err() {
                unsupported(reader, if yielding { YIELDING } else { DIRECT });
            }
            return if yielding { LOAD_FAILURE } else { UNAVAILABLE };
        }
    };
    if let Err(code) = check_host(reader, host) {
        return code;
    }
    let Some(slot) = last_object_slot
        .checked_add(1)
        .filter(|slot| *slot <= READER_SLOT_MASK)
    else {
        return 0;
    };
    let graph = Arc::clone(reader.runtime_graphs.entry(key).or_insert(graph));
    let driver = SavedDriver::new_runtime(key, graph, priority);
    let handle = (u32::from(DRIVER_TAG) << 24) | slot;
    reader.runtime_drivers.insert(handle, driver);
    reader.runtime_driver_hosts.insert(handle, host);
    *last_object_slot = slot;
    handle
}

#[cfg(test)]
mod tests;
