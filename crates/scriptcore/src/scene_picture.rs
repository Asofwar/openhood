//! Screen capture data belongs to one continuous camera session.
mod capture;
mod effects;
mod profile;
pub(crate) use capture::{capture, request};
use std::{
    ffi::c_void,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Mutex, PoisonError,
    },
};

static FORCED: AtomicBool = AtomicBool::new(false);
static EPOCH: AtomicU64 = AtomicU64::new(0);
static COVERAGE: Mutex<Vec<u64>> = Mutex::new(Vec::new());

pub(crate) fn force(value: bool) {
    FORCED.store(value, Ordering::Release);
}

pub(crate) fn force_visibility() -> bool {
    FORCED.load(Ordering::Acquire)
}

pub(crate) fn reset() {
    force(false);
    enable(false);
}

pub(crate) fn enable(value: bool) {
    let mut words = COVERAGE.lock().unwrap_or_else(PoisonError::into_inner);
    let previous = EPOCH.load(Ordering::Relaxed);
    if (previous & 1 != 0) != value {
        words.clear();
        EPOCH.store(previous.wrapping_add(1), Ordering::Release);
    }
}

/// Even generations represent a closed camera. Zero tells the renderer to skip the pass.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_coverage_epoch_v1() -> u64 {
    let epoch = EPOCH.load(Ordering::Acquire);
    if epoch & 1 != 0 {
        epoch
    } else {
        0
    }
}

/// # Safety
/// The loaded scene library lends an aligned slice of GUID/rectangle pairs.
#[allow(unsafe_code)]
#[no_mangle]
pub unsafe extern "system" fn oh_publish_coverage_v1(epoch: u64, data: *const u64, len: usize) {
    if epoch == 0 || data.is_null() || len % 2 != 0 || len > (i32::MAX as usize) / 8 {
        return;
    }
    let mut words = COVERAGE.lock().unwrap_or_else(PoisonError::into_inner);
    if oh_coverage_epoch_v1() != epoch {
        return;
    }
    // SAFETY: the caller retains the slice until we copy each pair.
    let pairs = unsafe { std::slice::from_raw_parts(data, len) };
    words.clear();
    words.extend_from_slice(pairs);
}

pub(crate) fn coverage() -> *mut c_void {
    let words: Vec<u32> = COVERAGE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .flat_map(|&id| [id as u32, (id >> 32) as u32])
        .collect();
    crate::slots::allocate_counted_words(&words).unwrap_or_else(|error| {
        eprintln!("Cannot marshal screen coverage to Mono: {error:#}");
        std::ptr::null_mut()
    })
}

/// The original import returns a caller-owned SAFEARRAY(VT_UI8). A
/// successfully captured empty list still has a descriptor.
pub(crate) fn coverage_array() -> *mut c_void {
    let pairs = COVERAGE.lock().unwrap_or_else(PoisonError::into_inner);
    crate::native::safearray::allocate_allow_empty(&pairs[..]).unwrap_or_else(|error| {
        eprintln!("Cannot allocate screen coverage SAFEARRAY: {error:#}");
        std::ptr::null_mut()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(unsafe_code)]
    fn an_old_gpu_submission_cannot_repopulate_another_session() {
        let _serial = crate::saved_native_reader::TEST_WORLD
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        reset();
        enable(true);
        let epoch = oh_coverage_epoch_v1();
        let data = [0x1122334455667788u64, 0x12345678];
        let publish = || unsafe { oh_publish_coverage_v1(epoch, data.as_ptr(), data.len()) };
        publish();
        enable(true);
        assert_eq!(*COVERAGE.lock().unwrap(), data);
        enable(false);
        enable(true);
        publish();
        assert!(COVERAGE.lock().unwrap().is_empty());
        reset();
    }

    #[test]
    #[allow(unsafe_code)]
    fn raw_coverage_returns_an_owned_ui8_array_even_when_empty() {
        use crate::native::safearray;
        let _serial = crate::saved_native_reader::TEST_WORLD
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        reset();
        let empty = coverage_array();
        enable(true);
        let data = [
            0xfedcba9876543210u64,
            0x08102040,
            0x8000000000000001,
            0x10203040,
        ];
        // SAFETY: the input slice lives through publication. We own both
        // returned descriptors until their final destruction below.
        unsafe {
            oh_publish_coverage_v1(oh_coverage_epoch_v1(), data.as_ptr(), data.len());
            let captured = coverage_array();
            reset();
            assert_eq!(safearray::read::<u64>(empty), Some(Some(Vec::new())));
            assert_eq!(safearray::read::<u64>(captured), Some(Some(data.to_vec())));
            safearray::destroy(empty);
            safearray::destroy(captured);
        }
    }
}
