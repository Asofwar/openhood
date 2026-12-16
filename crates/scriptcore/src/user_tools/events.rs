//! Register at domain startup. Call the managed sinks without the reader or manager lock.
use oh_dbpf::Tgi;
use std::{ffi::c_void, sync::OnceLock};

type Register = extern "system" fn(usize);
type Notify = extern "system" fn(u32, u32, u32);
type World = extern "system" fn(u32, u64, u64, *const u8) -> i32;
static SINKS: OnceLock<(Register, Notify, World)> = OnceLock::new();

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
    } else if !token.is_null() {
        crate::saved_native_reader::record_unimplemented(
            "UserToolUtils_SetBuildBuyGenericCallbackImpl",
        );
    }
}

pub(crate) fn notify(kind: u32, tool: u32, product: u32) {
    if let Some((_, notify, _)) = SINKS.get() {
        notify(kind, tool, product);
    }
}

pub(crate) fn world(id: u32, target: u64, value: u64) -> bool {
    SINKS
        .get()
        .is_some_and(|(_, _, callback)| callback(id, target, value, std::ptr::null()) == 1)
}

pub(super) fn pickup(id: u64, created: bool, key: Tgi) {
    if let Some((_, _, callback)) = SINKS.get() {
        let bytes = crate::resources::managed_key_bytes(Some(key));
        callback(32, id, u64::from(created), bytes.as_ptr());
    }
}

pub(super) fn eyedropper(tool: u32, keys: [Tgi; 3]) {
    if let Some((_, _, callback)) = SINKS.get() {
        let bytes = keys.map(|key| crate::resources::managed_key_bytes(Some(key)));
        callback(65, 0, u64::from(tool), bytes.as_ptr().cast());
    }
}
