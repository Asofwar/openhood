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
    pub object: Option<u64>,
    pub object_model: Option<Tgi>,
    pub geometry_id: u32,
    pub material_id: u32,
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
}

type Completion = Box<dyn FnOnce(Vec<Scene>) + Send>;
struct Batch {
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
    enqueue(requests, finish);
    advance()
}

/// A fire-and-forget request starts at a simulation boundary, after the
/// managed caller has regained control.
pub(super) fn enqueue(requests: Vec<Request>, finish: impl FnOnce(Vec<Scene>) + Send + 'static) {
    lock().batches.push_back(Batch {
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
    // SAFETY: ScriptCore roots its PrepareThumbnailObjectCallback until
    // shutdown. This call runs on the script thread outside all queue locks.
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
    let mut state = lock();
    if state.driving || state.active.is_some() || state.batches.is_empty() {
        return;
    }
    state.driving = true;
    while state.active.is_none() {
        let Some(batch) = state.batches.front_mut() else {
            break;
        };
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
