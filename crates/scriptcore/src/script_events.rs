//! World registrations live for the managed domain, including the period
//! before a save reader exists. Never retain a pointer into a Mono string.
use std::{ffi::c_void, sync::OnceLock};

type Register = extern "system" fn(u32, u32, usize, usize);
type Query = extern "system" fn(u32, u64, &mut i32) -> i32;
static HANDLERS: OnceLock<(Register, Query)> = OnceLock::new();

type LotEvent = extern "system" fn(u32, u64, i32);
static LOT_EVENT: OnceLock<LotEvent> = OnceLock::new();

#[no_mangle]
pub extern "system" fn oh_world_lot_event_enable_v1(callback: Option<LotEvent>) -> i32 {
    i32::from(callback.is_some_and(|f| LOT_EVENT.set(f).is_ok()))
}

#[cfg(test)]
thread_local! {
    static LOT_EVENTS: std::cell::RefCell<Vec<(u32, u64, i32)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Lot events that this thread sent since the last call.
#[cfg(test)]
pub(crate) fn take_lot_events() -> Vec<(u32, u64, i32)> {
    LOT_EVENTS.take()
}

/// Deliver lifecycle notifications only after releasing the reader and the
/// package lock. An event handler may inspect the lot or edit it immediately.
pub(crate) fn lot_event(event: u32, id: u64, value: i32) {
    #[cfg(native_stubs)]
    crate::saved_native_reader::location_events::flush();
    #[cfg(test)]
    LOT_EVENTS.with_borrow_mut(|sent| sent.push((event, id, value)));
    if let Some(callback) = LOT_EVENT.get() {
        callback(event, id, value);
    }
}

type EffectFinished = extern "system" fn(u64);
static EFFECT_FINISHED: OnceLock<EffectFinished> = OnceLock::new();

#[no_mangle]
pub extern "system" fn oh_swarm_finished_enable_v1(callback: Option<EffectFinished>) -> i32 {
    i32::from(callback.is_some_and(|f| EFFECT_FINISHED.set(f).is_ok()))
}

#[cfg(all(test, native_stubs))]
thread_local! {
    static EFFECT_ENDS: std::cell::RefCell<Vec<u64>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Effects whose end this thread reported since the last call.
#[cfg(all(test, native_stubs))]
pub(crate) fn take_effect_ends() -> Vec<u64> {
    EFFECT_ENDS.take()
}

/// `VisualEffect.OnEffectFinished`. Its handlers start and stop effects, so
/// no reader or world lock may be held here.
#[cfg_attr(not(native_stubs), allow(dead_code))]
pub(crate) fn effect_finished(effect: u64) {
    #[cfg(all(test, native_stubs))]
    EFFECT_ENDS.with_borrow_mut(|sent| sent.push(effect));
    if let Some(callback) = EFFECT_FINISHED.get() {
        callback(effect);
    }
}

type ObjectEvent = extern "system" fn(u32, u64, u64, i32, i32);
static OBJECT_EVENT: OnceLock<ObjectEvent> = OnceLock::new();

#[no_mangle]
pub extern "system" fn oh_world_object_event_enable_v1(callback: Option<ObjectEvent>) -> i32 {
    i32::from(callback.is_some_and(|f| OBJECT_EVENT.set(f).is_ok()))
}

/// `OnObjectLotUpdate` (17) and `OnObjectPendingDestruction` (19), which has
/// no level or room. The handlers move and query objects: hold no lock here.
#[cfg(native_stubs)]
pub(crate) fn object_event(event: u32, object: u64, lot: u64, level: i32, room: i32) {
    if let Some(callback) = OBJECT_EVENT.get() {
        callback(event, object, lot, level, room);
    }
}

/// The two shelter answers for a developer trace, see `roof_above::traced`.
#[no_mangle]
pub extern "system" fn oh_world_shelter_v1(x: f32, y: f32, z: f32) -> i32 {
    crate::saved_native_reader::roof_above::traced([x, y, z])
}

type Intersection = extern "system" fn(u64, u64, &[[f32; 4]; 4]) -> i32;
static INTERSECTION: OnceLock<Intersection> = OnceLock::new();

#[no_mangle]
pub extern "system" fn oh_world_intersection_enable_v1(callback: Option<Intersection>) -> i32 {
    i32::from(callback.is_some_and(|f| INTERSECTION.set(f).is_ok()))
}

pub(crate) fn allows_intersection(first: u64, second: u64, matrix: &[[f32; 4]; 4]) -> bool {
    INTERSECTION
        .get()
        .is_some_and(|cb| cb(first, second, matrix) == 1)
}

#[no_mangle]
pub extern "system" fn oh_script_events_enable_v1(
    register: Option<Register>,
    query: Option<Query>,
) -> i32 {
    i32::from(
        register
            .zip(query)
            .is_some_and(|handlers| HANDLERS.set(handlers).is_ok()),
    )
}

pub(crate) fn method(id: u32, ty: *const u16, name: *const u16) {
    if let Some((register, _)) = HANDLERS.get().filter(|_| id < 76) {
        register(0, id, ty as usize, name as usize);
    }
}

pub(crate) fn camera_method(id: u32, ty: *const u16, name: *const u16) {
    if let Some((register, _)) = HANDLERS.get().filter(|_| id < 5) {
        register(2, id, ty as usize, name as usize);
    }
}

/// Swarm knows one event, the end of an effect.
pub(crate) fn effect_method(id: u32, ty: *const u16, name: *const u16) {
    if let Some((register, _)) = HANDLERS.get().filter(|_| id == 0) {
        register(3, id, ty as usize, name as usize);
    }
}

pub(crate) fn delegate(id: u32, callback: *mut c_void) {
    register_delegate(id, callback as usize);
}

fn register_delegate(id: u32, token: usize) {
    if let Some((register, _)) = HANDLERS.get().filter(|_| id < 76) {
        register(1, id, token, 0);
    }
}

/// # Safety
/// The original import lends a managed delegate interface, or null to clear
/// the handler. WorldEventBridge roots the delegate before this lease ends.
pub(crate) unsafe fn delegate_interface(id: u32, interface: *mut c_void) {
    if id >= 76 {
        return;
    }
    // SAFETY: the borrow is confined to this synchronous registration.
    let Some(token) = (unsafe { crate::native::delegate::Token::borrow(interface) }) else {
        eprintln!("World_RegisterCallbackDelegateImpl could not resolve event {id}");
        crate::saved_native_reader::record_unimplemented("World_RegisterCallbackDelegateImpl");
        return;
    };
    register_delegate(id, token.get());
}

/// Managed queries may call back into the simulation. No reader or world
/// lock may be held across this boundary.
pub(crate) fn depreciated_value(guid: u64) -> Option<i32> {
    let (_, query) = HANDLERS.get()?;
    let mut value = 0;
    (query(48, guid, &mut value) == 1).then_some(value)
}

/// `World.ShouldDoorBeVisibleInLiveMode`. A door hides without a handler.
#[cfg(native_stubs)]
pub(crate) fn door_stays_in_sight(guid: u64) -> bool {
    let mut visible = 0;
    HANDLERS
        .get()
        .is_some_and(|(_, query)| query(69, guid, &mut visible) == 1 && visible != 0)
}
