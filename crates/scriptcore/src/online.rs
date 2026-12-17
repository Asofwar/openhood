//! Host snapshots for the online-information service, independent of the
//! social session. No account secrets or game installation data are persisted.

pub(crate) mod events;
pub(crate) mod launcher;
pub(crate) mod share;
pub(crate) mod storefront;
pub(crate) mod telemetry;
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::BTreeMap,
    ffi::c_void,
    ptr::null_mut,
    sync::{LazyLock, Mutex, MutexGuard, PoisonError},
};

#[derive(Default, Deserialize)]
#[serde(default)]
struct Sharing {
    status: u32,
    registered: bool,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Report {
    logged_in: bool,
    info: u32,
    sharing: Vec<Sharing>,
    memories: u32,
    custom_memories: u32,
    entitlements: u32,
    user_id: String,
    persona: String,
    crossroads_url: String,
    blaze_url: String,
    unavailable_title: String,
    unavailable_message: String,
    unreachable: bool,
    check_domain: bool,
    launcher_running: bool,
    downloading: std::collections::BTreeSet<u64>,
    patch_available: bool,
    patch_ignored: bool,
    storefront: Option<crate::storefront::Catalog>,
}

impl Report {
    fn service(&self, mask: u32) -> Option<&Sharing> {
        if self.info == 0 {
            return None;
        }
        self.sharing.get(service_index(mask)?)
    }
    fn value(&self, field: Count) -> u32 {
        if self.info != 2 {
            return 0;
        }
        match field {
            Count::Shared => self.memories,
            Count::Custom => self.custom_memories,
            Count::Entitlements => self.entitlements,
        }
    }
}

pub(crate) enum Count {
    Shared,
    Custom,
    Entitlements,
}
pub(crate) enum Field {
    User,
    Persona,
    Crossroads,
    Blaze,
    Title,
    Message,
}

fn service_index(mask: u32) -> Option<usize> {
    // Default selects the most significant service, even for a combined mask.
    31usize.checked_sub(mask.leading_zeros() as usize)
}

#[derive(Default)]
struct State {
    report: Option<Report>,
    pending: bool,
    cookies: BTreeMap<i32, Vec<u16>>,
    launcher: launcher::Launcher,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| Mutex::new(State::default()));
fn lock() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Local, synchronous host dispatch. The receiver can post a snapshot before
/// returning or arrange for it to arrive on a later pass. Arguments must be
/// copied during the callback. No transport is installed in a standalone boot.
type Dispatch = extern "system" fn(*const u8, usize) -> u32;
static TRANSPORT: Mutex<Option<Dispatch>> = Mutex::new(None);

pub(super) fn has_transport() -> bool {
    TRANSPORT.lock().is_ok_and(|slot| slot.is_some())
}

#[no_mangle]
pub extern "system" fn oh_service_set_dispatch_v1(callback: Option<Dispatch>) -> i32 {
    let mut slot = TRANSPORT.lock().unwrap_or_else(PoisonError::into_inner);
    if slot.is_some() && callback.is_some() {
        return 0;
    }
    *slot = callback;
    drop(slot);
    if callback.is_none() {
        crate::download_content::challenges::reset();
        events::reset();
        crate::social::reset();
        crate::social::session::oh_session_set_text_reader_v1(None);
        *lock() = State::default();
    }
    1
}

pub(super) fn clear_session() {
    crate::download_content::challenges::reset();
    *lock() = State::default();
    events::reset();
}

pub(super) fn dispatch(operation: &str, arguments: serde_json::Value) -> Option<u32> {
    let send = (*TRANSPORT.lock().ok()?)?;
    let bytes = serde_json::to_vec(&json!({"op":operation,"args":arguments})).ok()?;
    Some(send(bytes.as_ptr(), bytes.len()))
}

/// # Safety
/// Supply an immutable UTF-8 JSON object for the call. A null, zero-length
/// input detaches the online-information service and discards session data.
#[no_mangle]
pub unsafe extern "system" fn oh_online_snapshot_v1(bytes: *const u8, len: usize) -> i32 {
    if bytes.is_null() && len == 0 {
        crate::download_content::challenges::reset();
        *lock() = State::default();
        return 1;
    }
    // SAFETY: the host lends the immutable buffer only through this call.
    let Some(mut report) = (unsafe { read_report::<Report>(bytes, len) }) else {
        return 0;
    };
    if report.info > 2 || report.sharing.len() > 32 || report.sharing.iter().any(|s| s.status > 2) {
        return 0;
    }
    let mut state = lock();
    let changed = state
        .report
        .as_ref()
        .is_some_and(|r| r.user_id != report.user_id || (r.logged_in && !report.logged_in));
    if changed {
        state.cookies.clear();
        crate::download_content::challenges::reset();
    }
    if let Some(catalog) = &mut report.storefront {
        if let Some(previous) = state
            .report
            .as_mut()
            .filter(|_| !changed)
            .and_then(|r| r.storefront.as_mut())
        {
            catalog.inherit(previous);
        } else {
            catalog.views = crate::download_content::featured::views().unwrap_or_default();
        }
    }
    state.report = Some(report);
    state.pending = false;
    1
}

pub(super) unsafe fn read_report<T: serde::de::DeserializeOwned>(
    bytes: *const u8,
    len: usize,
) -> Option<T> {
    if bytes.is_null() || len > isize::MAX as usize {
        return None;
    }
    // SAFETY: the host provides len readable bytes and the decoder owns the result.
    serde_json::from_slice(unsafe { std::slice::from_raw_parts(bytes, len) }).ok()
}

pub(crate) fn info() -> u32 {
    lock().report.as_ref().map_or(0, |r| r.info)
}
pub(crate) fn count(field: Count) -> u32 {
    lock().report.as_ref().map_or(0, |r| r.value(field))
}
pub(crate) fn sharing_status(mask: u32) -> u32 {
    lock()
        .report
        .as_ref()
        .and_then(|r| r.service(mask))
        .map_or(0, |s| s.status)
}
pub(crate) fn enabled(mask: u32, registration: bool) -> i8 {
    i8::from(
        lock()
            .report
            .as_ref()
            .filter(|r| r.info == 2)
            .and_then(|r| r.service(mask))
            .is_some_and(|s| {
                if registration {
                    s.registered
                } else {
                    s.status == 1
                }
            }),
    )
}
pub(crate) fn unregister(mask: u32) {
    if let Some(index) = service_index(mask) {
        if lock().report.is_some() {
            dispatch("unregister_sharing", json!([index]));
        }
    }
}

pub(crate) fn logged_in() -> i8 {
    i8::from(lock().report.as_ref().is_some_and(|r| r.logged_in))
}
pub(crate) fn unreachable() -> i8 {
    i8::from(lock().report.as_ref().map_or(true, |r| r.unreachable))
}
pub(crate) fn complete() -> i8 {
    i8::from(!lock().pending)
}
pub(crate) fn refresh() {
    {
        let mut state = lock();
        if state.pending {
            return;
        }
        state.pending = true;
    }
    if !matches!(dispatch("refresh_online", json!([])), Some(1)) {
        let mut state = lock();
        if state.pending {
            state.pending = false;
            if let Some(r) = state.report.as_mut() {
                r.unreachable = true;
            }
        }
    }
}

pub(crate) fn text(field: Field) -> *mut c_void {
    let state = lock();
    let Some(r) = state.report.as_ref() else {
        return null_mut();
    };
    let value = match field {
        Field::User => &r.user_id,
        Field::Persona => &r.persona,
        Field::Crossroads => &r.crossroads_url,
        Field::Blaze => &r.blaze_url,
        Field::Title => &r.unavailable_title,
        Field::Message => &r.unavailable_message,
    };
    if value.is_empty() {
        return null_mut();
    }
    wide(&value.encode_utf16().collect::<Vec<_>>())
}

pub(super) fn wide(units: &[u16]) -> *mut c_void {
    crate::resources::task_string(units, 0).map_or(null_mut(), |p| p.cast())
}

pub(crate) fn cookie(key: i32) -> *mut c_void {
    wide(lock().cookies.get(&key).map_or(&[][..], Vec::as_slice))
}

pub(crate) fn store_cookie(key: i32, value: Option<Vec<u16>>) {
    if let Some(value) = value {
        lock().cookies.insert(key, value);
    }
}

#[link(name = "wininet")]
extern "system" {
    fn InternetGetConnectedState(flags: *mut u32, reserved: u32) -> i32;
}
pub(crate) fn connected() -> i8 {
    let mut flags = 0;
    // SAFETY: the Windows API writes one DWORD and requires reserved=0.
    i8::from(unsafe { InternetGetConnectedState(&mut flags, 0) } != 0)
}

fn domain(url: &str) -> &str {
    let host = url.split_once("://").map_or(url, |(_, s)| s);
    host.split(['/', '\\', ':']).next().unwrap_or_default()
}

pub(crate) fn check_url(url: Option<Vec<u16>>) -> i8 {
    if connected() == 0 {
        return 0;
    }
    if let Some(url) = url.filter(|_| lock().report.as_ref().is_some_and(|r| r.check_domain)) {
        let url = String::from_utf16_lossy(&url);
        if let Some(status) = dispatch("check_domain", json!([domain(&url)])) {
            return i8::from(status != 0);
        }
    }
    1
}

/// The provider can read a borrowed package during synchronous dispatch.
/// Tokens are independent for nested requests and expire on every exit.
static PAYLOADS: LazyLock<Mutex<BTreeMap<u64, std::sync::Arc<[u8]>>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));

pub(super) fn with_payload<T>(data: Vec<u8>, send: impl FnOnce(u64, usize) -> T) -> T {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    struct Borrowed(u64);
    impl Drop for Borrowed {
        fn drop(&mut self) {
            PAYLOADS
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&self.0);
        }
    }
    let length = data.len();
    let token = Borrowed(NEXT.fetch_add(1, Ordering::Relaxed));
    PAYLOADS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(token.0, data.into());
    send(token.0, length)
}

/// # Safety
/// The application supplies capacity writable bytes. A null buffer reports
/// the required length. An expired token always reports zero.
#[no_mangle]
pub unsafe extern "system" fn oh_service_payload_v1(
    token: u64,
    out: *mut u8,
    capacity: usize,
) -> usize {
    let data = PAYLOADS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&token)
        .cloned();
    let Some(data) = data else {
        return 0;
    };
    if !out.is_null() && capacity >= data.len() {
        // SAFETY: The application owns the supplied output and the source
        // remains alive through this copy even on concurrent cancellation.
        unsafe {
            std::ptr::copy_nonoverlapping(data.as_ptr(), out, data.len());
        }
    }
    data.len()
}

#[cfg(test)]
mod tests {
    #[test]
    fn request_payload_cannot_be_adopted_after_dispatch() {
        let id = super::with_payload(vec![1, 7, 9], |id, n| {
            let mut buf = [0u8; 3];
            // SAFETY: buf has room for the whole payload.
            assert_eq!(
                unsafe { super::oh_service_payload_v1(id, buf.as_mut_ptr(), buf.len()) },
                n
            );
            assert_eq!(buf, [1, 7, 9]);
            id
        });
        // SAFETY: A null target only queries the size.
        assert_eq!(
            unsafe { super::oh_service_payload_v1(id, std::ptr::null_mut(), 0) },
            0
        );
    }
    use super::*;
    #[test]
    fn anonymous_access_sees_status_and_keeps_entitlements_private() {
        let mut r = Report {
            info: 1,
            sharing: vec![
                Sharing::default(),
                Sharing::default(),
                Sharing {
                    registered: true,
                    status: 2,
                },
            ],
            entitlements: 13,
            ..Default::default()
        };
        assert_eq!(r.service(5).unwrap().status, 2);
        assert!(r.service(0).is_none() && r.service(8).is_none());
        assert_eq!(r.value(Count::Entitlements), 0);
        r.info = 2;
        assert_eq!(r.value(Count::Entitlements), 13);
        assert_eq!(service_index(0x8000_0001), Some(31));
    }
    #[test]
    fn connection_check_extracts_the_host_only() {
        assert_eq!(
            domain("https://example.invalid:18080/path"),
            "example.invalid"
        );
        assert_eq!(domain("test.invalid\\path"), "test.invalid");
    }
}
