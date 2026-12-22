//! The renderer copies only changed lots. The borrowed aperture slice
//! remains live for one synchronous call after releasing the reader lock.

use oh_world::lot_build::Opening;
use std::ffi::c_void;

pub type BuildSinkV2 = extern "system" fn(*mut c_void, *const Opening, usize, u32);
pub type VisitBuildV2 = extern "system" fn(u64, u64, Option<BuildSinkV2>, *mut c_void) -> u64;
pub const VISIT_BUILD_V2: &[u8] = b"oh_saved_visit_build_v2\0";

#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_saved_visit_build_v2(
    lot: u64,
    previous: u64,
    sink: Option<BuildSinkV2>,
    context: *mut c_void,
) -> u64 {
    let Some(sink) = sink else { return u64::MAX };
    let Some(snapshot) = crate::saved_native_reader::rooms::changes::frame(lot, previous) else {
        return previous;
    };
    sink(
        context,
        snapshot.openings.as_ptr(),
        snapshot.openings.len(),
        u32::from(snapshot.cleared),
    );
    snapshot.revision
}
