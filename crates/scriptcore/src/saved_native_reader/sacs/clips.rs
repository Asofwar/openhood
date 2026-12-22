//! A diagnostic query takes one snapshot. Returning a registry token instead
//! of an address lets a late or repeated destroy leave other callers alone.
use oh_dbpf::Tgi;
use std::{
    collections::BTreeMap,
    ffi::c_void,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex, OnceLock,
    },
};

use super::super::{record_unimplemented, READERS};
use super::strings::output;
use crate::sim_frame::SimSampleV1;

type Sink = extern "system" fn(*mut c_void, u64, usize) -> i32;
static SINK: OnceLock<Sink> = OnceLock::new();
static NEXT: AtomicUsize = AtomicUsize::new(1);
type Entries = Vec<(u32, String)>;
static HANDLES: Mutex<BTreeMap<usize, Entries>> = Mutex::new(BTreeMap::new());

#[no_mangle]
pub extern "system" fn oh_sacs_enable_clip_info(sink: Option<Sink>) -> i32 {
    i32::from(sink.is_some_and(|s| SINK.set(s).is_ok()))
}

fn description(s: &SimSampleV1) -> String {
    let key = Tgi {
        type_id: oh_formats::types::CLIP,
        group: s.clip_group,
        instance: s.clip_instance,
    };
    crate::object_factory::saved_or_catalog(key)
        .ok()
        .flatten()
        .and_then(|data| oh_formats::clip::name(&data).ok().map(str::to_owned))
        .unwrap_or_else(|| "<Unknown>".to_owned())
}

fn describe(samples: &[SimSampleV1]) -> Entries {
    let mut rows = Entries::new();
    let mut remaining = samples;
    while let Some(head) = remaining.first() {
        let n = remaining
            .iter()
            .take_while(|s| s.priority == head.priority)
            .count();
        let mut label = description(head);
        for other in &remaining[1..n] {
            label = format!(
                "PhaseBlend({label}, {} : {:.2})",
                description(other),
                other.weight
            );
        }
        if label.len() > 255 {
            let mut limit = 255;
            while !label.is_char_boundary(limit) {
                limit -= 1;
            }
            label.truncate(limit);
        }
        rows.push((head.priority, label));
        remaining = &remaining[n..];
    }
    rows
}

fn insert(rows: Entries) -> Option<usize> {
    let mut handles = HANDLES.lock().ok()?;
    loop {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        if id != 0 {
            if let std::collections::btree_map::Entry::Vacant(entry) = handles.entry(id) {
                entry.insert(rows);
                return Some(id);
            }
        }
    }
}

pub(crate) fn count(object: u64, callback: *mut c_void) -> i32 {
    let samples = {
        let Ok(readers) = READERS.lock() else {
            return 0;
        };
        let Some(reader) = readers.active.as_ref() else {
            return 0;
        };
        if reader.world.handle_for_guid(object).is_none() {
            return 0;
        }
        reader
            .components
            .get(&object)
            .and_then(|c| c.active_clip_samples())
    };
    let (id, n) = if let Some(samples) = samples {
        let rows = describe(&samples);
        let n = i32::try_from(rows.len()).unwrap_or(i32::MAX);
        let Some(id) = insert(rows) else { return 0 };
        (id, n)
    } else {
        (0, 0)
    };
    // Callers may synchronously inspect or release the token.
    let status = match SINK.get() {
        Some(sink) if !callback.is_null() => sink(callback, crate::tasks::oh_task_current(), id),
        _ => 0,
    };
    if status != 1 {
        destroy(id as *mut c_void);
        if !callback.is_null() && !crate::callback::ran(status) {
            record_unimplemented("SACS_GetActiveClipCountImpl");
        }
    }
    n
}

pub(crate) fn destroy(token: *mut c_void) {
    if let Ok(mut handles) = HANDLES.lock() {
        handles.remove(&(token as usize));
    }
}

fn lookup(id: usize, index: u32) -> (u32, String) {
    HANDLES
        .lock()
        .ok()
        .and_then(|h| h.get(&id)?.get(index as usize).cloned())
        .unwrap_or_else(|| (10000, String::new()))
}

/// The import supplies a writable priority word for the duration of this call.
pub(crate) unsafe fn info(token: *mut c_void, index: u32, priority: *mut c_void) -> *mut c_void {
    let (value, name) = lookup(token as usize, index);
    if !priority.is_null() {
        // SAFETY: the managed by-reference argument is one UInt32.
        unsafe { priority.cast::<u32>().write_unaligned(value) };
    }
    output(Some(&name))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tokens_are_independent_of_the_owner_and_each_other() {
        let a = insert(vec![(17, "once".into())]).unwrap();
        let b = insert(vec![(2, "loop".into())]).unwrap();
        assert_eq!(lookup(a, 0), (17, "once".into()));
        assert_eq!(lookup(b, 1), (10000, String::new()));
        destroy(a as *mut c_void);
        destroy(a as *mut c_void);
        assert_eq!(lookup(a, 0), (10000, String::new()));
        assert_eq!(lookup(b, 0), (2, "loop".into()));
        destroy(b as *mut c_void);
    }
}
