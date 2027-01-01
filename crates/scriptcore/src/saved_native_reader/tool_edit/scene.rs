//! Transfer only the active lot's changed streams to the scene loader.
use crate::{lot_terrain::LotEditV1, save_resource_scope};
use std::ffi::c_void;

/// # Safety
/// The caller supplies a live visitor and compatible context for this call.
/// The visitor must consume each borrowed stream before returning.
#[allow(unsafe_code)]
#[no_mangle]
pub unsafe extern "system" fn oh_saved_visit_lot_edits_v1(
    lot: u64,
    context: *mut c_void,
    callback: Option<LotEditV1>,
) -> i32 {
    let Some(callback) = callback else {
        return 0;
    };
    // Retain one snapshot for the entire traversal. No lock survives into
    // the renderer. A concurrent mutation will publish its own revision.
    let package = match save_resource_scope::active_package() {
        Ok(None) => return 1,
        Ok(Some(package)) => super::preview::package(lot, &package)
            .or_else(|| super::ground::package(lot, &package))
            .unwrap_or(package),
        Err(_) => return 0,
    };
    for entry in package
        .entries()
        .iter()
        .filter(|e| e.tgi.instance == lot && package.is_edited(e))
    {
        let data = if entry.has_stream() {
            let Ok(data) = package.read(entry) else {
                return 0;
            };
            Some(data)
        } else {
            None
        };
        let (ptr, len) = data
            .as_deref()
            .map_or((std::ptr::null(), 0), |bytes| (bytes.as_ptr(), bytes.len()));
        // SAFETY: the decoded stream stays alive through the synchronous call.
        if unsafe { callback(context, entry.tgi.type_id, entry.tgi.group, ptr, len) } != 1 {
            return 0;
        }
    }
    1
}
