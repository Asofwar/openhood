//! ScriptCore prepares one thumbnail scene at a time. The delegate can
//! complete immediately, or return after scheduling a simulator task.
use crate::saved_native_reader::object_clone::Preview;
use crate::{sim_builder, sim_models::Model};
use oh_dbpf::Tgi;
use std::{
    collections::VecDeque,
    sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError},
};

#[derive(Default)]
pub(crate) struct Scene {
    pub object: Option<u64>,
    pub object_model: Option<Tgi>,
    pub object_design: Option<oh_assets::compositor::Raster>,
    pub geometry_id: u32,
    pub material_id: u32,
    pub(crate) copies: Vec<Preview>,
    pub poses: Vec<Tgi>,
    pub rigs: Vec<Tgi>,
    pub models: Vec<Arc<Model>>,
    pub bones: Vec<Arc<sim_builder::bones::Pose>>,
    pub builders: Vec<u32>,
    pub offsets: Vec<[f32; 3]>,
    pub rotations: Vec<f32>,
    pub namespaces: Vec<u32>,
    pub occult: Vec<u32>,
    pub camera: Option<u32>,
    pub lot_view: Option<[f32; 3]>,
}

#[derive(Clone, Copy)]
pub(crate) struct Request {
    pub template: u64,
    pub target: u64,
    pub index: i32,
    pub values: [u32; 3],
    pub size: i32,
    pub kind: u32,
}
impl Request {
    pub(crate) fn outfit(key: Tgi, index: i32, size: u32) -> Self {
        Self {
            template: key.type_id.into(),
            target: key.instance,
            index,
            values: [key.group, 0, 0],
            size: size as i32,
            kind: 3,
        }
    }

    /// A part or a preset of the character editor. The scripts put it on a Sim
    /// that suits `age_gender`. They dress a human only when the species says so,
    /// but most installed parts for humans leave it out.
    pub(crate) fn part(key: Tgi, preset: i32, mut age_gender: u32, size: u32) -> Self {
        if age_gender & 0xcf00 == 0 {
            age_gender |= 0x100;
        }
        Self {
            template: key.type_id.into(),
            target: key.instance,
            index: preset,
            values: [age_gender, 0, key.group],
            size: size as i32,
            kind: 1,
        }
    }
}

type Completion = Box<dyn FnOnce(Vec<Scene>) + Send>;
struct Batch {
    /// The picture takes the place of one that the player already sees.
    urgent: bool,
    requests: VecDeque<Request>,
    results: Vec<Scene>,
    finish: Completion,
}

#[derive(Default)]
struct Queue {
    batches: VecDeque<Batch>,
    active: Option<Scene>,
    driving: bool,
    serial: u64,
}

impl Queue {
    /// An urgent batch goes before those that wait, but not into the one that
    /// is under way, nor before an earlier urgent one.
    fn push(&mut self, batch: Batch) {
        let begun =
            self.active.is_some() || self.batches.front().is_some_and(|b| !b.results.is_empty());
        let place = if batch.urgent {
            let waiting = self.batches.iter().skip(usize::from(begun));
            let ahead = waiting.take_while(|other| other.urgent).count();
            (usize::from(begun) + ahead).min(self.batches.len())
        } else {
            self.batches.len()
        };
        self.batches.insert(place, batch);
    }
}

fn lock() -> MutexGuard<'static, Queue> {
    static STATE: LazyLock<Mutex<Queue>> = LazyLock::new(Mutex::default);
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn reset() {
    let old = {
        let mut state = lock();
        state.serial = state.serial.wrapping_add(1);
        (state.active.take(), std::mem::take(&mut state.batches))
    };
    drop(old);
}

pub(crate) fn submit(requests: Vec<Request>, finish: impl FnOnce(Vec<Scene>) + Send + 'static) {
    enqueue(requests, false, finish);
    drive(true)
}

/// A fire-and-forget request starts at a simulation boundary, after the
/// managed caller has regained control. An urgent one goes before the others.
pub(crate) fn enqueue(
    requests: Vec<Request>,
    urgent: bool,
    finish: impl FnOnce(Vec<Scene>) + Send + 'static,
) {
    lock().push(Batch {
        urgent,
        requests: requests.into(),
        results: Vec::new(),
        finish: Box::new(finish),
    });
}

pub(crate) fn edit(operation: impl FnOnce(&mut Scene)) -> u64 {
    if let Some(scene) = lock().active.as_mut() {
        operation(scene)
    }
    // The managed wrappers declare a wide result but discard it. These
    // native methods only append to the scene and have no return payload.
    0
}

/// Do not hold the preparation lock while reserving a clone in the world.
pub(crate) fn clone_object(source: u64) -> u64 {
    let serial = {
        let state = lock();
        if state.active.is_none() {
            return 0;
        }
        state.serial
    };
    let Some(copy) = Preview::new(source) else {
        return 0;
    };
    let mut state = lock();
    if serial != state.serial {
        return 0;
    }
    let Some(scene) = state.active.as_mut() else {
        return 0;
    };
    let guid = copy.guid();
    scene.copies.push(copy);
    guid
}

pub(crate) fn set_object(guid: u64) -> u64 {
    let serial = {
        let state = lock();
        if state.active.is_none() {
            return 0;
        }
        state.serial
    };
    let model = super::preview::scene_model(guid);
    let mut state = lock();
    if serial == state.serial {
        if let Some(scene) = state.active.as_mut() {
            scene.object = (guid != 0).then_some(guid);
            scene.object_model = model;
        }
    }
    0
}

pub(crate) fn model(handle: u32) -> u64 {
    if let Some(model) = sim_builder::model::lookup(handle) {
        return edit(|scene| scene.models.push(model));
    }
    0
}

pub(crate) fn builder(handle: u32) -> u64 {
    if sim_builder::is_live(handle) {
        return edit(|scene| scene.builders.push(handle));
    }
    0
}

pub(crate) fn bones(handle: u32) -> u64 {
    if let Some(pose) = sim_builder::bones::get(handle) {
        return edit(|scene| scene.bones.push(pose));
    }
    0
}

fn complete(state: &mut Queue) {
    if let Some(scene) = state.active.take() {
        if let Some(batch) = state.batches.front_mut() {
            batch.results.push(scene)
        }
    }
}

pub(crate) fn notify() {
    let mut state = lock();
    if state.active.is_none() {
        return;
    }
    complete(&mut state);
    drop(state);
    advance()
}

fn prepare(request: Request) -> bool {
    type Prepare = unsafe extern "system" fn(u64, u64, i32, u32, u32, i32, u32, u32) -> i32;
    let Some([address, _]) = *super::CALLBACKS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
    else {
        return false;
    };
    if address == 0 {
        return false;
    }
    let [first, second, last] = request.values;
    // SAFETY: the slot holds the native entry point of the rooted
    // PrepareThumbnailObjectCallback, `bool(u64, u64, i32, u32, u32, i32,
    // u32, u32)` with a four-byte result. This call runs on the script
    // thread outside all queue locks.
    let callback: Prepare = unsafe { std::mem::transmute(address) };
    unsafe {
        callback(
            request.template,
            request.target,
            request.index,
            first,
            second,
            request.size,
            request.kind,
            last,
        ) != 0
    }
}

pub(crate) fn advance() {
    drive(false)
}

/// Scenes of a list wait while others are still to be painted, unless their
/// caller waits for them.
fn drive(awaited: bool) {
    let mut state = lock();
    if state.driving || state.active.is_some() || state.batches.is_empty() {
        return;
    }
    state.driving = true;
    while state.active.is_none() {
        let Some(batch) = state.batches.front_mut() else {
            break;
        };
        let fresh = !batch.urgent && batch.results.is_empty() && !batch.requests.is_empty();
        if fresh && !awaited && super::painter::is_crowded() {
            break;
        }
        if let Some(request) = batch.requests.pop_front() {
            state.serial = state.serial.wrapping_add(1);
            let ticket = state.serial;
            state.active = Some(Scene::default());
            drop(state);
            let accepted = prepare(request);
            state = lock();
            if ticket == state.serial && !accepted {
                complete(&mut state)
            }
            // Lot preparation is synchronous in ScriptCore. The other
            // requests signal completion from their separate simulator task.
            if ticket == state.serial && request.kind == 4 {
                complete(&mut state)
            }
        } else {
            let Some(done) = state.batches.pop_front() else {
                break;
            };
            drop(state);
            (done.finish)(done.results);
            state = lock();
        }
    }
    state.driving = false;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_without_a_species_is_put_on_a_human() {
        // A top of the base game.
        let key = Tgi {
            type_id: oh_formats::types::CASP,
            group: 0,
            instance: 0x0092_3FBB_2C10_C55E,
        };
        let flags = |age_gender| Request::part(key, 0, age_gender, 0).values[0];
        assert_eq!(flags(0x1_2030), 0x1_2130);
        for named in [0x2130, 0x0320, 0x0420] {
            assert_eq!(flags(named), named);
        }
    }

    #[test]
    fn an_urgent_portrait_goes_before_a_list_but_not_into_a_begun_batch() {
        let outfit = Tgi {
            type_id: 0,
            group: 0,
            instance: 1,
        };
        let batch = |size, urgent| Batch {
            urgent,
            requests: [Request::outfit(outfit, 0, size)].into(),
            results: Vec::new(),
            finish: Box::new(drop),
        };
        let order = |queue: &Queue| -> Vec<i32> {
            let sizes = |batch: &Batch| batch.requests.iter().map(|r| r.size).next();
            queue.batches.iter().filter_map(sizes).collect()
        };
        let mut queue = Queue::default();
        for (size, urgent) in [(1, false), (2, false), (10, true), (11, true), (3, false)] {
            queue.push(batch(size, urgent));
        }
        assert_eq!(order(&queue), [10, 11, 1, 2, 3]);
        queue.active = Some(Scene::default());
        queue.push(batch(12, true));
        assert_eq!(order(&queue), [10, 11, 12, 1, 2, 3]);
        queue.batches.drain(..3);
        queue.push(batch(13, true));
        assert_eq!(order(&queue), [1, 13, 2, 3]);
    }
}
