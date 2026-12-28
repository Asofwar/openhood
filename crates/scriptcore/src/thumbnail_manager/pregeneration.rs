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
pub(crate) use render::{design_scene, picture};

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
}

// One preparation and one retirement per description, even when its output
// vector includes several sizes.
type Job = Vec<Target>;

#[derive(Default)]
struct Batch {
    jobs: VecDeque<Job>,
    progress: Progress,
    images: BTreeMap<Tgi, Arc<[u8]>>,
    pending: bool,
}

type Session = Arc<Mutex<Batch>>;
static SESSION: Mutex<Option<Session>> = Mutex::new(None);

fn selection() -> Option<u32> {
    static FLAGS: OnceLock<Option<u32>> = OnceLock::new();
    *FLAGS.get_or_init(|| {
        std::env::var("OPENHOOD_BOOT_GENERATE_THUMBNAILS")
            .ok()
            .map(|selection| catalog::selection(&selection))
    })
}

thread_local! {
    // Only requests made by the start delegate belong to its declared count.
    static MANAGED: RefCell<Option<Vec<Job>>> = const { RefCell::new(None) };
}

pub(crate) fn collect<I: Iterator<Item = Target>>(requests: impl FnOnce() -> I) {
    MANAGED.with_borrow_mut(|slot| {
        if let Some(targets) = slot {
            let job: Job = requests().collect();
            if !job.is_empty() {
                targets.push(job);
            }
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
    // Avoid touching the manager locks in the ordinary UI image path.
    selection()?;
    session()?
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .images
        .get(&key)
        .cloned()
}

fn finish(batch: &Session, job: Job, draw: impl Fn(Target) -> Option<Vec<u8>>) {
    // A late completion retains only its original session, never the next
    // manager's cache or counters.
    for target in job {
        let Some(bytes) = draw(target).filter(|image| !image.is_empty()) else {
            continue;
        };
        let mut state = batch.lock().unwrap_or_else(PoisonError::into_inner);
        state.images.insert(target.key, bytes.into());
        state.progress.succeeded = state.progress.succeeded.wrapping_add(1);
    }
    let mut state = batch.lock().unwrap_or_else(PoisonError::into_inner);
    state.pending = false;
    state.progress.processed = state.progress.processed.wrapping_add(1);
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
        state.progress.total = jobs
            .iter()
            .fold(0u32, |total, job| total.wrapping_add(job.len() as u32));
        state.jobs = jobs;
    }
    if callback != 0 {
        type Start = unsafe extern "system" fn(u32) -> u32;
        // SAFETY: the slot holds the native entry point of the rooted
        // StartPregenerationCallback, `u32(u32)`. Dispatch is on the
        // simulation thread, with no queue, window or manager lock held.
        let invoke: Start = unsafe { std::mem::transmute(callback) };
        MANAGED.set(Some(Vec::new()));
        let count = unsafe { invoke(flags) };
        let requests = MANAGED.take().unwrap_or_default();
        let mut state = batch.lock().unwrap_or_else(PoisonError::into_inner);
        state.progress.total = state.progress.total.wrapping_add(count);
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
/// before another request can be processed.
#[no_mangle]
pub extern "system" fn oh_thumbnail_pregeneration_step() -> i32 {
    std::panic::catch_unwind(step).unwrap_or(-1)
}

fn step() -> i32 {
    let Some(flags) = selection() else {
        return -1;
    };
    let Some(batch) = session().or_else(|| start(flags)) else {
        return -1;
    };
    let job = {
        let mut state = batch.lock().unwrap_or_else(PoisonError::into_inner);
        if state.pending {
            return 2;
        }
        let Some(job) = state.jobs.pop_front() else {
            return 0;
        };
        state.pending = true;
        job
    };
    if let Some(request) = job.first().copied().and_then(preparation_request) {
        preparation::enqueue(vec![request], false, move |scenes| {
            finish(&batch, job, |target| {
                render::outfit(target, scenes.first()?)
            });
        });
        2
    } else {
        finish(&batch, job, render::images());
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
    fn cas_preparation_keeps_the_resource_group_separate_from_the_age_mask() {
        let mut tile = target();
        tile.source.type_id = types::CASP;
        tile.source.group = 0x2000_0007;
        tile.key.type_id = 0x626f_60ce;
        tile.age_gender = 0x2120;
        tile.preset = 17;
        let request = preparation_request(tile).unwrap();
        assert_eq!(request.kind, 1);
        assert_eq!(request.size, 2);
        assert_eq!(request.index, 17);
        assert_eq!(request.values, [0x2120, 0, 0x2000_0007]);
        tile.source.type_id = types::SIMO;
        let outfit = preparation_request(tile).unwrap();
        assert_eq!(outfit.kind, 3);
        assert_eq!(outfit.values, [0x2000_0007, 0, 0]);
    }

    #[test]
    fn a_failed_size_retires_without_publishing_bytes() {
        let batch = Arc::new(Mutex::new(Batch::default()));
        batch.lock().unwrap().progress.total = 2;
        let key = target().key;
        finish(&batch, vec![target()], |_| None);
        assert_eq!(batch.lock().unwrap().progress.packed(), (2 << 20) | 1);
        assert!(batch.lock().unwrap().images.is_empty());
        finish(&batch, vec![target()], |_| Some(vec![1, 2]));
        let state = batch.lock().unwrap();
        assert_eq!(state.progress.packed(), (1 << 40) | (2 << 20) | 2);
        assert_eq!(&*state.images[&key], &[1, 2]);
    }

    #[test]
    fn one_job_counts_once_even_when_two_of_three_sizes_succeed() {
        let batch = Arc::new(Mutex::new(Batch::default()));
        let job: Job = (0..3)
            .map(|size| {
                let mut image = target();
                image.key.type_id = 0x0580_a2b4 + size;
                image
            })
            .collect();
        batch.lock().unwrap().progress.total = job.len() as u32;
        finish(&batch, job, |t| (t.key.type_id & 3 != 1).then_some(vec![1]));
        let state = batch.lock().unwrap();
        assert_eq!(state.progress.packed(), (2 << 40) | (3 << 20) | 1);
        assert_eq!(state.images.len(), 2);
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
