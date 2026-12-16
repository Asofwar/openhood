//! Application-owned sessions. The application supplies the final status
//! before returning from login. Sensitive strings never enter the snapshot,
//! JSON dispatch, trace, or cache. Only the caller that requested one receives it.
use super::*;
use crate::native::SERVICES;
use std::sync::RwLock;

type CopyText = unsafe extern "system" fn(*const u16, usize) -> *mut c_void;
type Reader = extern "system" fn(u32, u32, CopyText) -> *mut c_void;
static READER: RwLock<Option<Reader>> = RwLock::new(None);

/// The trusted application may provide a value already available to this
/// session by returning the supplied copier's result, or null. Kind 0 is
/// product registration, 1 the online session and 2 the social session.
/// The reader must not unregister itself during invocation.
#[no_mangle]
pub extern "system" fn oh_session_set_text_reader_v1(reader: Option<Reader>) -> i32 {
    let mut slot = READER.write().unwrap_or_else(PoisonError::into_inner);
    if reader.is_some() && slot.is_some() {
        return 0;
    }
    *slot = reader;
    1
}

unsafe extern "system" fn copy_text(units: *const u16, len: usize) -> *mut c_void {
    if units.is_null() || len > isize::MAX as usize / 2 {
        return null_mut();
    }
    // SAFETY: the provider lends len immutable UTF-16 units through this call.
    online::wide(unsafe { std::slice::from_raw_parts(units, len) })
}
pub(crate) fn provided(kind: u32, product: u32) -> *mut c_void {
    let reader = READER.read().unwrap_or_else(PoisonError::into_inner);
    if let Some(read) = *reader {
        return read(kind, product, copy_text);
    }
    if kind == 1 {
        null_mut()
    } else {
        online::wide(&[])
    }
}
pub(crate) fn highest() -> u32 {
    lock().highest_product
}
pub(crate) fn account() -> i64 {
    lock().own_id.unwrap_or(0)
}
pub(crate) fn share(twitter: bool) -> i32 {
    let s = lock();
    if twitter {
        s.share_twitter
    } else {
        s.share_fb
    }
}
pub(crate) fn launcher() -> i8 {
    i8::from(lock().external_session)
}

fn login_result(state: u32) -> u32 {
    match state {
        8 => 0,
        3..=6 => state - 1,
        _ => 1,
    }
}
pub(crate) fn login() -> u32 {
    if SERVICES.social_state() == 8 {
        return 0;
    }
    if SERVICES.social_state() != 1 {
        lock().gifting.begin_session();
    }
    let Some(result) = online::dispatch("social_login", json!([])) else {
        return 1;
    };
    if result != 0 {
        return result;
    }
    let status = login_result(SERVICES.social_state());
    if status == 0 {
        events::social(0, 18, 0);
    }
    status
}
pub(crate) fn logout(clear: i32) -> u32 {
    let was_active = SERVICES.social_state() == 8;
    let result = online::dispatch("social_logout", json!([clear as u8 != 0]));
    online::clear_session();
    reset();
    if !was_active {
        return 1;
    }
    match result {
        Some(0) => {
            events::social(1, 19, 0);
            0
        }
        Some(other) => other,
        None => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn login_uses_the_final_account_state() {
        assert_eq!(
            [0, 1, 2, 3, 4, 5, 6, 7, 8].map(login_result),
            [1, 1, 1, 2, 3, 4, 5, 1, 0]
        );
    }
}
