//! Register at domain startup. Call the managed sinks without the reader or manager lock.
use oh_dbpf::Tgi;
use std::sync::atomic::{AtomicBool, Ordering};
use std::{ffi::c_void, sync::OnceLock};

type Register = extern "system" fn(usize);
type Notify = extern "system" fn(u32, u32, u32);
type World = extern "system" fn(u32, u64, u64, *const u8) -> i32;
static SINKS: OnceLock<(Register, Notify, World)> = OnceLock::new();
static WAITING_FOR_CATALOG: AtomicBool = AtomicBool::new(false);

/// The managed bridge owns all three callbacks for the lifetime of its domain.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_user_tool_callbacks_v1(
    register: Option<Register>,
    notify: Option<Notify>,
    world: Option<World>,
) -> i32 {
    let (Some(register), Some(notify), Some(world)) = (register, notify, world) else {
        return 0;
    };
    i32::from(SINKS.set((register, notify, world)).is_ok())
}

pub(crate) fn register(token: *mut c_void) {
    if let Some((register, _, _)) = SINKS.get() {
        register(token as usize);
        WAITING_FOR_CATALOG.store(!token.is_null(), Ordering::Release);
    } else if !token.is_null() {
        crate::saved_native_reader::record_unimplemented(
            "UserToolUtils_SetBuildBuyGenericCallbackImpl",
        );
    }
}

/// # Safety
/// `callback` is null or the borrowed IUnknown of a managed System.Delegate.
/// The bridge resolves the temporary token synchronously and roots the
/// delegate itself. Raw interface ownership remains with the caller.
#[allow(unsafe_code)]
pub(crate) unsafe fn register_interface(callback: *mut c_void) {
    // SAFETY: guaranteed by the original P/Invoke signature.
    let Some(token) = (unsafe { crate::native::delegate::Token::borrow(callback) }) else {
        crate::saved_native_reader::record_unimplemented(
            "UserToolUtils_SetBuildBuyGenericCallbackImpl",
        );
        return;
    };
    register(token.get() as *mut c_void);
}

pub(crate) fn notify(kind: u32, tool: u32, product: u32) {
    if let Some((_, notify, _)) = SINKS.get() {
        notify(kind, tool, product);
    }
}

pub(super) fn advance() {
    if WAITING_FOR_CATALOG.load(Ordering::Acquire)
        && crate::catalog_products::loaded()
        && WAITING_FOR_CATALOG.swap(false, Ordering::AcqRel)
    {
        notify(0, 0, 0);
    }
    if crate::download_content::collections::refresh() {
        notify(5, 0, 0);
    }
}

pub(crate) fn world(id: u32, target: u64, value: u64) -> bool {
    crate::saved_native_reader::location_events::flush();
    SINKS
        .get()
        .is_some_and(|(_, _, callback)| callback(id, target, value, std::ptr::null()) == 1)
}

/// A question of the tools about the family funds. No handler answers zero.
pub(super) fn ask(id: u32) -> i32 {
    crate::saved_native_reader::location_events::flush();
    SINKS
        .get()
        .map_or(0, |(_, _, callback)| callback(id, 0, 0, std::ptr::null()))
}

/// The balloon of a purchase that the family cannot pay, over its place.
pub(crate) fn cannot_afford([x, y, z]: [f32; 3]) {
    const CODE: u64 = 24;
    if let Some((_, _, callback)) = SINKS.get() {
        let mut data = Vec::with_capacity(36);
        for coordinate in [x, y, z] {
            data.extend(coordinate.to_le_bytes());
        }
        let text = "CantAfford";
        data.extend((text.len() as i32).to_le_bytes());
        data.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        callback(63, 0, CODE, data.as_ptr());
    }
}

/// Pickup types of World event 32.
#[derive(Clone, Copy)]
pub(crate) enum Pickup {
    Grabbed = 0,
    Created = 1,
    UndoGrab = 3,
}

pub(crate) fn pickup(id: u64, kind: Pickup, key: Tgi) {
    // A handler reads the place of the object, as with every other event.
    crate::saved_native_reader::location_events::flush();
    if let Some((_, _, callback)) = SINKS.get() {
        let bytes = crate::resources::managed_key_bytes(Some(key));
        callback(32, id, kind as u64, bytes.as_ptr());
    }
}

pub(crate) fn slot(id: u64, link: oh_world::native_objects::NativeParent, placed: Option<bool>) {
    if let Some((_, _, callback)) = SINKS.get() {
        let mut data = [0; 5];
        data[..4].copy_from_slice(&link.slot_hash.to_le_bytes());
        data[4] = u8::from(placed == Some(true));
        callback(
            if placed.is_some() { 36 } else { 34 },
            id,
            link.guid,
            data.as_ptr(),
        );
    }
}

pub(super) fn pattern(product: Tgi, preset: Tgi) {
    if let Some((_, _, callback)) = SINKS.get() {
        let mut bytes = [0; 32];
        bytes[..16].copy_from_slice(&crate::resources::managed_key_bytes(Some(product)));
        bytes[16..].copy_from_slice(&crate::resources::managed_key_bytes(Some(preset)));
        callback(23, 0, 0, bytes.as_ptr());
    }
}

pub(super) fn eyedropper(tool: u32, keys: [Tgi; 3], xml: Option<&[u16]>) {
    if let Some((_, _, callback)) = SINKS.get() {
        let mut bytes = Vec::with_capacity(52);
        for key in keys {
            bytes.extend(crate::resources::managed_key_bytes(Some(key)));
        }
        let units = xml
            .and_then(|text| i32::try_from(text.len()).ok())
            .unwrap_or(-1);
        bytes.extend(units.to_le_bytes());
        if let Some(text) = xml.filter(|_| units > 0) {
            bytes.extend(text.iter().flat_map(|unit| unit.to_le_bytes()));
        }
        callback(65, 0, u64::from(tool), bytes.as_ptr());
    }
}
