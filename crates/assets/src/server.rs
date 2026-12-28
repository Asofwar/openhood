use std::{
    any::{Any, TypeId},
    collections::{BTreeSet, HashMap},
    marker::PhantomData,
    ops::Deref,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex, OnceLock, Weak,
    },
    thread,
};

use anyhow::{ensure, Result};
use oh_dbpf::Tgi;
use oh_vfs::Vfs;

type Value = Arc<dyn Any + Send + Sync>;
type Decoder = Arc<dyn Fn(&Vfs, Tgi) -> Result<LoadedAsset<Value>> + Send + Sync>;
type Key = (TypeId, Tgi);
type Entry = OnceLock<std::result::Result<Value, Failure>>;

/// Why a request has no value.
struct Failure {
    error: Arc<str>,
    /// Set when the resource is sound and only found no room.
    refusal: Option<Refusal>,
}

/// A decoded value that would have fitted beside fewer pinned ones.
#[derive(Clone, Copy)]
struct Refusal {
    bytes: usize,
    distance: f32,
}

impl From<String> for Failure {
    fn from(error: String) -> Self {
        Self {
            error: error.into(),
            refusal: None,
        }
    }
}

/// A decoded asset and the bytes it holds while resident.
pub struct LoadedAsset<T> {
    value: T,
    bytes: usize,
}

impl<T> LoadedAsset<T> {
    /// Reports the retained allocation size, including dependent resources owned by the value.
    pub fn new(value: T, bytes: usize) -> Self {
        Self { value, bytes }
    }
}

/// Nonblocking snapshot of an asset request.
pub enum AssetState<T> {
    Loading,
    Ready(AssetRef<T>),
    Failed(Arc<str>),
}

/// A ready value that remains pinned in the cache for its lifetime.
pub struct AssetRef<T> {
    value: Arc<T>,
    _lease: Handle<T>,
}

impl<T> Deref for AssetRef<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.value
    }
}

/// A reference-counted request. Clones share a single decode.
pub struct Handle<T> {
    key: Key,
    shared: Weak<Shared>,
    entry: Option<Arc<Entry>>,
    kind: PhantomData<fn() -> T>,
}

impl<T> Clone for Handle<T> {
    fn clone(&self) -> Self {
        Self {
            key: self.key,
            shared: self.shared.clone(),
            entry: self.entry.clone(),
            kind: PhantomData,
        }
    }
}

impl<T> Handle<T> {
    /// Releases this request and discards its result when no other leases remain.
    /// A decode already running may finish, but it cannot publish to a replacement request.
    pub fn discard(mut self) {
        let Some(shared) = self.shared.upgrade() else {
            return;
        };
        let mut cache = shared.cache.lock().unwrap();
        drop(self.entry.take());
        let unused = cache
            .records
            .get(&self.key)
            .is_some_and(|record| Arc::strong_count(&record.entry) == 1);
        if unused {
            let record = cache.records.remove(&self.key).unwrap();
            if let Some((job, _)) = &record.pending {
                cache.queue.remove(job);
            }
            cache.metrics.resident_bytes -= record.bytes;
            drop(cache);
            drop(record);
        }
    }
}

impl<T> Handle<T> {
    fn refusal(&self) -> Option<Refusal> {
        self.entry.as_deref()?.get()?.as_ref().err()?.refusal
    }

    /// Whether the resource only waits for memory. [`AssetServer::renew`] asks
    /// for it again.
    pub fn is_refused(&self) -> bool {
        self.refusal().is_some()
    }
}

impl<T: Send + Sync + 'static> Handle<T> {
    /// Returns the current state without waiting for the worker.
    pub fn state(&self) -> AssetState<T> {
        match self.entry.as_deref().and_then(Entry::get) {
            None => AssetState::Loading,
            Some(Err(failure)) => AssetState::Failed(failure.error.clone()),
            Some(Ok(value)) => match Arc::clone(value).downcast() {
                Ok(value) => AssetState::Ready(AssetRef {
                    value,
                    _lease: self.clone(),
                }),
                Err(_) => AssetState::Failed("asset value has the wrong registered type".into()),
            },
        }
    }
}

impl<T> Drop for Handle<T> {
    fn drop(&mut self) {
        if self.entry.is_none() {
            return;
        }
        let Some(shared) = self.shared.upgrade() else {
            return;
        };
        let mut cache = shared.cache.lock().unwrap();
        drop(self.entry.take());
        if let Some(record) = cache.records.get(&self.key) {
            if Arc::strong_count(&record.entry) == 1 {
                let queue_item = record.pending.as_ref().map(|pending| pending.0);
                if let Some(item) = queue_item {
                    cache.queue.remove(&item);
                    cache.records.remove(&self.key);
                } else if matches!(record.entry.get(), Some(Err(_))) {
                    cache.records.remove(&self.key);
                }
            }
        }
        let evicted = cache.trim();
        drop(cache);
        drop(evicted);
    }
}

/// Cumulative worker/cache counters and the current byte budget.
#[derive(Clone, Copy, Debug, Default)]
pub struct Metrics {
    pub loads: u64,
    pub cache_hits: u64,
    pub evictions: u64,
    pub resident_bytes: usize,
    pub budget_bytes: usize,
    /// Requests that are queued or currently decoding.
    pub pending: usize,
}

/// Typed asynchronous asset cache backed by a shared VFS.
pub struct AssetServer {
    shared: Arc<Shared>,
    decoders: HashMap<TypeId, Decoder>,
}

impl AssetServer {
    /// Provides indexed resources for callers resolving scene-level dependencies.
    pub fn vfs(&self) -> &Vfs {
        &self.shared.vfs
    }

    /// Hands out the package mount without a borrow of this server.
    pub fn shared_vfs(&self) -> SharedVfs {
        SharedVfs(Arc::clone(&self.shared))
    }

    /// Starts a bounded number of decoder threads with a soft resident byte limit.
    ///
    /// Assets with live handles stay resident even when their total exceeds the limit.
    pub fn new(vfs: Vfs, workers: usize, budget_bytes: usize) -> Result<Self> {
        Self::open(vfs, workers, budget_bytes, false)
    }

    /// Starts workers with a strict limit on admitted decoded payloads.
    ///
    /// Idle entries can be evicted. A decode that cannot fit alongside pinned
    /// entries reports failure; [`Self::renew`] asks for it again when they are
    /// gone. Worker scratch allocations are outside this limit.
    /// These servers load scenery while the game runs, so of the
    /// workers of all of them only one at a time does not yield to it.
    pub fn with_resident_limit(vfs: Vfs, workers: usize, budget_bytes: usize) -> Result<Self> {
        Self::open(vfs, workers, budget_bytes, true)
    }

    /// Tells whether the scenery of this server is on screen. If not, it gives
    /// way to the one that is.
    pub fn set_watched(&self, watched: bool) {
        self.shared.watched.store(watched, Ordering::Relaxed);
    }

    fn open(vfs: Vfs, workers: usize, budget_bytes: usize, strict: bool) -> Result<Self> {
        ensure!(workers > 0, "asset pool needs at least one worker");
        let server = Self {
            shared: Arc::new(Shared {
                vfs,
                available: Condvar::new(),
                strict,
                watched: AtomicBool::new(true),
                cache: Mutex::new(Cache {
                    metrics: Metrics {
                        budget_bytes,
                        ..Metrics::default()
                    },
                    ..Cache::default()
                }),
            }),
            decoders: HashMap::new(),
        };
        for index in 0..workers {
            let shared = server.shared.clone();
            thread::Builder::new()
                .name(format!("asset-{index}"))
                .spawn(move || shared.run())?;
        }
        Ok(server)
    }

    /// Registers the worker function for a concrete asset type.
    pub fn register<T, F>(&mut self, decode: F) -> Result<()>
    where
        T: Send + Sync + 'static,
        F: Fn(&Vfs, Tgi) -> Result<LoadedAsset<T>> + Send + Sync + 'static,
    {
        let kind = TypeId::of::<T>();
        ensure!(
            !self.decoders.contains_key(&kind),
            "asset type already registered"
        );
        self.decoders.insert(
            kind,
            Arc::new(move |vfs, key| {
                let LoadedAsset { value, bytes } = decode(vfs, key)?;
                Ok(LoadedAsset {
                    value: Arc::new(value),
                    bytes,
                })
            }),
        );
        Ok(())
    }

    /// Queues a foreground request or returns the existing handle.
    pub fn load<T: Send + Sync + 'static>(&self, key: Tgi) -> Handle<T> {
        self.load_at_distance(key, 0.0)
    }

    /// Queues a request by camera distance, nearest first and FIFO within equal distances.
    ///
    /// Requesting a pending key at a shorter distance promotes its existing job.
    pub fn load_at_distance<T: Send + Sync + 'static>(&self, tgi: Tgi, distance: f32) -> Handle<T> {
        let key = (TypeId::of::<T>(), tgi);
        let Some(decoder) = self.decoders.get(&key.0) else {
            return Handle {
                key,
                shared: Weak::new(),
                entry: Some(Arc::new(OnceLock::from(Err(
                    "no decoder registered for this asset type"
                        .to_owned()
                        .into(),
                )))),
                kind: PhantomData,
            };
        };
        let distance = if distance.is_nan() {
            f32::INFINITY
        } else if distance <= 0.0 {
            0.0
        } else {
            distance
        }
        .to_bits();
        let mut cache = self.shared.cache.lock().unwrap();
        let serial = cache.stamp;
        cache.stamp += 1;
        let entry = if let Some(record) = cache.records.get_mut(&key) {
            record.used = serial;
            let entry = record.entry.clone();
            let promotion = record.pending.as_mut().and_then(|(item, _)| {
                if distance >= item.distance {
                    return None;
                }
                let previous = *item;
                item.distance = distance;
                Some((previous, *item))
            });
            if let Some((previous, current)) = promotion {
                cache.queue.remove(&previous);
                cache.queue.insert(current);
            }
            cache.metrics.cache_hits += 1;
            entry
        } else {
            let item = Job {
                distance,
                serial,
                key,
            };
            let entry = Arc::new(Entry::new());
            cache.records.insert(
                key,
                Record {
                    entry: entry.clone(),
                    used: serial,
                    bytes: 0,
                    pending: Some((item, decoder.clone())),
                },
            );
            cache.queue.insert(item);
            self.shared.available.notify_one();
            entry
        };
        Handle {
            key,
            shared: Arc::downgrade(&self.shared),
            entry: Some(entry),
            kind: PhantomData,
        }
    }

    /// Repeats a request that found no room, as soon as the assets in use leave
    /// enough. Every other handle stays as it is.
    pub fn renew<T: Send + Sync + 'static>(&self, handle: &mut Handle<T>) {
        let Some(refusal) = handle.refusal() else {
            return;
        };
        {
            let mut cache = self.shared.cache.lock().unwrap();
            // Others may still hold the refused request; they renew their own.
            // Once one of them did, its request serves this handle too.
            let same = |record: &Record| {
                (handle.entry.as_ref()).is_some_and(|entry| Arc::ptr_eq(entry, &record.entry))
            };
            if cache.records.get(&handle.key).map_or(true, same) {
                let pinned: usize = (cache.records.values())
                    .filter(|record| Arc::strong_count(&record.entry) > 1)
                    .map(|record| record.bytes)
                    .sum();
                if pinned.saturating_add(refusal.bytes) > cache.metrics.budget_bytes {
                    return;
                }
                cache.records.remove(&handle.key);
            }
        }
        *handle = self.load_at_distance(handle.key.1, refusal.distance);
    }

    /// Returns a consistent snapshot of the cache counters and accounting.
    pub fn metrics(&self) -> Metrics {
        let cache = self.shared.cache.lock().unwrap();
        Metrics {
            pending: cache.queue.len() + cache.running,
            ..cache.metrics
        }
    }
}

impl Drop for AssetServer {
    fn drop(&mut self) {
        let mut cache = self.shared.cache.lock().unwrap();
        cache.stopping = true;
        for item in std::mem::take(&mut cache.queue) {
            if let Some(record) = cache.records.remove(&item.key) {
                let _ = record
                    .entry
                    .set(Err("asset server stopped".to_owned().into()));
            }
        }
        self.shared.available.notify_all();
    }
}

struct Shared {
    vfs: Vfs,
    available: Condvar,
    /// This scenery is on screen, that of a neighbour gives way to it.
    watched: AtomicBool,
    strict: bool,
    cache: Mutex<Cache>,
}

/// The package mount of a server for work on other threads. It outlives the
/// server, so such work needs no borrow of the lot it belongs to.
#[derive(Clone)]
pub struct SharedVfs(Arc<Shared>);

impl std::ops::Deref for SharedVfs {
    type Target = Vfs;

    fn deref(&self) -> &Vfs {
        &self.0.vfs
    }
}

impl Shared {
    fn run(&self) {
        loop {
            let mut cache = self.cache.lock().unwrap();
            let (key, distance, entry, decoder) = loop {
                if cache.stopping {
                    return;
                }
                if let Some(item) = cache.queue.pop_first() {
                    let record = cache.records.get_mut(&item.key).unwrap();
                    let (_, decoder) = record.pending.take().unwrap();
                    let entry = Arc::downgrade(&record.entry);
                    cache.metrics.loads += 1;
                    cache.running += 1;
                    break (item.key, item.distance, entry, decoder);
                }
                cache = self.available.wait(cache).unwrap();
            };
            drop(cache);

            let decoded = {
                #[cfg(feature = "profiling")]
                let _zone = tracy_client::Client::running()
                    .map(|client| client.span(tracy_client::span_location!("Decode resource"), 0));
                let decode = || catch_unwind(AssertUnwindSafe(|| decoder(&self.vfs, key.1)));
                if self.strict {
                    crate::background::share(self.watched.load(Ordering::Relaxed), decode)
                } else {
                    decode()
                }
                .unwrap_or_else(|_| Err(anyhow::anyhow!("decoder panicked for {}", key.1)))
            };
            let mut cache = self.cache.lock().unwrap();
            cache.running -= 1;
            let current = cache
                .records
                .get(&key)
                .is_some_and(|record| std::ptr::eq(entry.as_ptr(), Arc::as_ptr(&record.entry)));
            if !current {
                drop(cache);
                drop(decoded);
                continue;
            }
            let mut evicted = Vec::new();
            let mut rejected = None;
            let mut refusal = None;
            let value = decoded.and_then(|asset| {
                if self.strict {
                    if let Some(limit) = cache.metrics.budget_bytes.checked_sub(asset.bytes) {
                        evicted = cache.trim_to(limit);
                    }
                }
                let total = cache.metrics.resident_bytes.checked_add(asset.bytes);
                let Some(total) =
                    total.filter(|&bytes| !self.strict || bytes <= cache.metrics.budget_bytes)
                else {
                    refusal = (asset.bytes <= cache.metrics.budget_bytes).then_some(Refusal {
                        bytes: asset.bytes,
                        distance: f32::from_bits(distance),
                    });
                    rejected = Some(asset.value);
                    anyhow::bail!("resident asset budget exceeded");
                };
                cache.metrics.resident_bytes = total;
                cache.records.get_mut(&key).unwrap().bytes = asset.bytes;
                Ok(asset.value)
            });
            let record = &cache.records[&key];
            if value.is_err() && Arc::strong_count(&record.entry) == 1 {
                cache.records.remove(&key);
            } else {
                let _ = record.entry.set(value.map_err(|error| Failure {
                    error: format!("{error:#}").into(),
                    refusal,
                }));
            }
            evicted.extend(cache.trim());
            drop(cache);
            drop((evicted, rejected));
        }
    }
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
struct Job {
    distance: u32,
    serial: u64,
    key: Key,
}

struct Record {
    entry: Arc<Entry>,
    used: u64,
    bytes: usize,
    pending: Option<(Job, Decoder)>,
}

#[derive(Default)]
struct Cache {
    records: HashMap<Key, Record>,
    queue: BTreeSet<Job>,
    stamp: u64,
    running: usize,
    stopping: bool,
    metrics: Metrics,
}

impl Cache {
    // Detach evicted data under the lock and let the caller release it outside.
    fn trim(&mut self) -> Vec<Record> {
        self.trim_to(self.metrics.budget_bytes)
    }

    fn trim_to(&mut self, limit: usize) -> Vec<Record> {
        let mut evicted = Vec::new();
        while self.metrics.resident_bytes > limit {
            let oldest = self
                .records
                .iter()
                .filter(|(_, record)| record.bytes != 0 && Arc::strong_count(&record.entry) == 1)
                .min_by_key(|(_, record)| record.used)
                .map(|(&key, _)| key);
            let Some(key) = oldest else { break };
            let record = self.records.remove(&key).unwrap();
            self.metrics.resident_bytes -= record.bytes;
            self.metrics.evictions += 1;
            evicted.push(record);
        }
        evicted
    }
}
