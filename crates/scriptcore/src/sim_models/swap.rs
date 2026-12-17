//! Immutable model replacements produced by the existing character workers.

use std::sync::{
    atomic::{AtomicU32, Ordering},
    Arc, OnceLock, PoisonError,
};

use anyhow::Result;
use oh_assets::AssetServer;

use super::{assemble_into, Job, SavedSim, State, MODELS};

pub(crate) mod callbacks;
use callbacks::Callback;

/// Geometry crosses the DLL boundary under an opaque, nonzero cache handle.
/// The placement handle and GUID stay unchanged when the outfit changes.
pub(crate) fn next_frame_handle() -> u32 {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    NEXT.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
        .expect("Sim frame handle space exhausted")
}

#[derive(Default)]
pub(super) struct Replacement {
    result: Arc<OnceLock<State>>,
    callback: Option<Callback>,
}

/// A completed delayed request may still own its old scene model until
/// the script accepts it. This does not keep the request queue busy.
pub(crate) fn service_pending() -> bool {
    let models = MODELS.lock().unwrap_or_else(PoisonError::into_inner);
    models.as_ref().is_some_and(|registry| {
        registry
            .nodes
            .values()
            .any(|node| matches!(node, State::Building))
            || registry
                .delayed
                .values()
                .chain(registry.activating.values())
                .any(|next| next.result.get().is_none())
    })
}

impl Replacement {
    fn publish(&mut self, owner: u32, guid: u64, node: &mut State) -> bool {
        let Some(result) = self.result.get() else {
            return false;
        };
        *node = result.clone();
        self.notify(owner, guid);
        true
    }

    fn notify(&mut self, owner: u32, guid: u64) {
        if let Some(callback) = self.callback.take() {
            callback.ready(owner, guid);
        }
    }
}

/// Install an already assembled model without opening a SIMO or dispatching
/// an outfit job. A delayed assignment is ready on its first simulation tick.
pub(crate) fn install(
    owner: u32,
    guid: u64,
    model: Option<Arc<super::Model>>,
    deferred: bool,
    callback: Option<Callback>,
) {
    let mut models = MODELS.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(registry) = models.as_mut().filter(|r| r.owner == owner) else {
        return;
    };
    let state = model.map_or(State::Failed, State::Built);
    let node = registry.nodes.entry(guid).or_insert(State::Failed);
    if deferred {
        registry.delayed.insert(
            guid,
            Replacement {
                result: Arc::new(OnceLock::from(state)),
                callback,
            },
        );
    } else {
        registry.activating.remove(&guid);
        *node = state;
    }
}

/// The presence of a ready callback selects deferred activation.
pub(crate) fn request(owner: u32, sim: SavedSim, callback: Option<Callback>) -> Result<()> {
    let guid = sim.guid;
    let mut models = MODELS.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(registry) = models
        .as_mut()
        .filter(|r| r.owner == owner && r.nodes.contains_key(&guid))
    else {
        // The scene could not find a model node. The script must still be woken.
        if let Some(callback) = callback {
            callback.ready(owner, guid);
        }
        return Ok(());
    };
    let mut next = Replacement {
        result: Arc::default(),
        callback,
    };
    let job = Job {
        sim,
        replacement: Some(Arc::downgrade(&next.result)),
    };
    if registry.created.send(job).is_err() {
        next.notify(owner, guid);
        anyhow::bail!("Sim model worker disconnected");
    }
    if next.callback.is_some() {
        registry.delayed.insert(guid, next);
    } else {
        registry.activating.insert(guid, next);
    }
    Ok(())
}

/// The worker only publishes to its own slot. Dropping the pending replacement
/// cancels delivery even if the next job has the same GUID and outfit key.
pub(crate) fn build(job: Job, server: Option<&AssetServer>) {
    let Some(target) = job.replacement else {
        return;
    };
    if target.strong_count() == 0 {
        return;
    }
    let deliver = |_: u64, state| {
        if let Some(slot) = target.upgrade() {
            let _ = slot.set(state);
        }
    };
    if let Some(server) = server {
        assemble_into(server, &[job.sim], deliver);
    } else {
        deliver(job.sim.guid, State::Failed);
    }
}

/// Complete is allowed before the worker finishes. Keep displaying the old
/// geometry until the replacement arrives unless the result is already ready.
pub(crate) fn complete(owner: u32, guid: u64) {
    let mut models = MODELS.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(registry) = models.as_mut().filter(|r| r.owner == owner) else {
        return;
    };
    if let (Some(mut next), Some(node)) = (
        registry.delayed.remove(&guid),
        registry.nodes.get_mut(&guid),
    ) {
        // A previously requested immediate swap cannot overwrite this one.
        registry.activating.remove(&guid);
        if !next.publish(owner, guid, node) {
            registry.activating.insert(guid, next);
        }
    }
}

/// Only the simulator thread may enter Mono. A callback can itself complete,
/// abort or start another swap, so neither model nor reader lock may be held.
pub(crate) fn advance() {
    {
        let mut models = MODELS.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(registry) = models.as_mut() {
            registry.activating.retain(|&guid, next| {
                registry
                    .nodes
                    .get_mut(&guid)
                    .is_some_and(|node| !next.publish(registry.owner, guid, node))
            });
            for (&guid, next) in &mut registry.delayed {
                if next.result.get().is_some() {
                    next.notify(registry.owner, guid);
                }
            }
        }
    }
    callbacks::dispatch();
}
