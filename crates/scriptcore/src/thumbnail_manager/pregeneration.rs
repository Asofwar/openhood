//! The optional startup pass owns its counters and generated images. Ordinary
//! UI, save, and photo requests never appear in this pass's progress.
use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use oh_dbpf::Tgi;
use oh_formats::types;

use super::preparation::{self, Request};
use crate::resources;

mod catalog;
mod render;

#[derive(Clone, Copy)]
pub(crate) struct Target {
    pub source: Tgi,
    pub key: Tgi,
    pub extent: [u32; 2],
    pub age_gender: u32,
    pub preset: i32,
    pub camera: i32,
    pub technique: i32,
    pub geometry: u32,
    pub material: u32,
}

#[derive(Default)]
struct Progress {
    processed: u32,
    total: u32,
    succeeded: u32,
}

impl Progress {
    fn packed(&self) -> u64 {
        // The separate high flag remains clear in the retail build, including
        // while jobs are pending. The wrapper masks each counter on read.
        (u64::from(self.succeeded) << 40)
            .wrapping_add(u64::from(self.total) << 20)
            .wrapping_add(u64::from(self.processed))
    }

    fn retire(&mut self, success: bool) {
        self.processed = self.processed.wrapping_add(1);
        self.succeeded = self.succeeded.wrapping_add(u32::from(success));
    }
}

#[derive(Default)]
struct Batch {
    jobs: VecDeque<Target>,
    progress: Progress,
    images: BTreeMap<Tgi, Arc<[u8]>>,
    pending: bool,
}

type Session = Arc<Mutex<Batch>>;
static SESSION: Mutex<Option<Session>> = Mutex::new(None);

thread_local! {
    // Only requests made by the start delegate belong to its declared count.
    static MANAGED: RefCell<Option<Vec<Target>>> = const { RefCell::new(None) };
}

pub(crate) fn collect<I: Iterator<Item = Target>>(requests: impl FnOnce() -> I) {
    MANAGED.with_borrow_mut(|slot| {
        if let Some(targets) = slot {
            targets.extend(requests());
        }
    });
}

fn session() -> Option<Session> {
    SESSION
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

pub(super) fn reset() {
    let old = SESSION
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    drop(old);
}

pub(crate) fn status() -> u64 {
    if !super::is_active() {
        return 0;
    }
    session().map_or(0, |batch| {
        batch
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .progress
            .packed()
    })
}

pub(crate) fn packed(key: Tgi) -> Option<Arc<[u8]>> {
    session()?
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .images
        .get(&key)
        .cloned()
}

fn finish(batch: &Session, key: Tgi, image: Option<Vec<u8>>) {
    // A late completion retains only its original session, never the next
    // manager's cache or counters.
    let mut state = batch.lock().unwrap_or_else(PoisonError::into_inner);
    state.pending = false;
    let image = image.filter(|bytes| !bytes.is_empty());
    state.progress.retire(image.is_some());
    if let Some(bytes) = image {
        state.images.insert(key, bytes.into());
    }
}

fn start(flags: u32) -> Option<Session> {
    let [_, callback] = (*super::CALLBACKS
        .lock()
        .unwrap_or_else(PoisonError::into_inner))?;
    resources::catalog_index()?;
    let vfs = resources::player_vfs().ok()?;
    let batch = Arc::new(Mutex::new(Batch::default()));
    {
        let mut session = SESSION.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(current) = session.as_ref() {
            return Some(current.clone());
        }
        *session = Some(batch.clone());
    }
    let jobs = catalog::jobs(vfs, flags);
    {
        let mut state = batch.lock().unwrap_or_else(PoisonError::into_inner);
        state.progress.total = jobs.len() as u32;
        state.jobs = jobs;
    }
    if callback != 0 {
        type Start = unsafe extern "system" fn(u32) -> u32;
        // SAFETY: ScriptCore registers and roots this delegate. Dispatch is on
        // the simulation thread, with no queue, window or manager lock held.
        let invoke: Start = unsafe { std::mem::transmute(callback) };
        MANAGED.set(Some(Vec::new()));
        let count = unsafe { invoke(flags) };
        let requests = MANAGED.take().unwrap_or_default();
        let mut state = batch.lock().unwrap_or_else(PoisonError::into_inner);
        state.progress.total = state.progress.total.wrapping_add(count);
        // A managed caller counts even an image rejected by the factory. It
        // has already returned and no rendering ticket can arrive for it.
        let rejected = count.saturating_sub(requests.len() as u32);
        state.progress.processed = state.progress.processed.wrapping_add(rejected);
        state.jobs.extend(requests);
    }
    Some(batch)
}

fn preparation_request(target: Target) -> Option<Request> {
    let source = target.source;
    let size = target.key.type_id & 3;
    match source.type_id {
        types::SIMO | catalog::COAT => Some(Request::outfit(source, target.preset, size)),
        types::CASP | types::FUR_BLEND | types::COMPOUND_BLEND | types::SKIN_TONE_PRESET => {
            Some(Request {
                template: u64::from(source.type_id),
                target: source.instance,
                index: target.preset,
                values: [target.age_gender, 0, source.group],
                size: size as i32,
                kind: 1,
            })
        }
        _ => None,
    }
}

/// The startup host calls this only after the original managed hooks have
/// been registered. A managed preparation must regain a scheduler permit
/// before another size can be processed.
#[no_mangle]
pub extern "system" fn oh_thumbnail_pregeneration_step() -> i32 {
    std::panic::catch_unwind(step).unwrap_or(-1)
}

fn step() -> i32 {
    static FLAGS: OnceLock<Option<u32>> = OnceLock::new();
    let Some(flags) = *FLAGS.get_or_init(|| {
        std::env::var("OPENHOOD_BOOT_GENERATE_THUMBNAILS")
            .ok()
            .map(|selection| catalog::selection(&selection))
    }) else {
        return -1;
    };
    let Some(batch) = session().or_else(|| start(flags)) else {
        return -1;
    };
    let target = {
        let mut state = batch.lock().unwrap_or_else(PoisonError::into_inner);
        if state.pending {
            return 2;
        }
        let Some(target) = state.jobs.pop_front() else {
            return 0;
        };
        state.pending = true;
        target
    };
    if let Some(image) = render::archived(target) {
        finish(&batch, target.key, Some(image));
        return 1;
    }
    if let Some(request) = preparation_request(target) {
        preparation::enqueue(vec![request], move |scenes| {
            let image = scenes
                .first()
                .and_then(|scene| render::outfit(target, scene));
            finish(&batch, target.key, image);
        });
        2
    } else {
        finish(&batch, target.key, render::image(target));
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target() -> Target {
        let key = Tgi {
            type_id: types::MODL,
            instance: 1,
            group: 0,
        };
        Target {
            source: key,
            key,
            extent: [1; 2],
            age_gender: 0,
            preset: 0,
            camera: 0,
            technique: 0,
            geometry: 0,
            material: 0,
        }
    }

    #[test]
    fn a_failed_size_retires_without_publishing_bytes() {
        let batch = Arc::new(Mutex::new(Batch::default()));
        batch.lock().unwrap().progress.total = 2;
        let key = target().key;
        finish(&batch, key, None);
        assert_eq!(batch.lock().unwrap().progress.packed(), (2 << 20) | 1);
        assert!(batch.lock().unwrap().images.is_empty());
        finish(&batch, key, Some(vec![1, 2]));
        let state = batch.lock().unwrap();
        assert_eq!(state.progress.packed(), (1 << 40) | (2 << 20) | 2);
        assert_eq!(&*state.images[&key], &[1, 2]);
    }

    #[test]
    fn collection_is_local_to_the_start_callback() {
        collect(|| std::iter::once(target()));
        assert!(MANAGED.take().is_none());
        MANAGED.set(Some(Vec::new()));
        collect(|| std::iter::once(target()));
        assert_eq!(MANAGED.take().unwrap().len(), 1);
        collect(|| std::iter::once(target()));
        assert!(MANAGED.take().is_none());
    }
}
