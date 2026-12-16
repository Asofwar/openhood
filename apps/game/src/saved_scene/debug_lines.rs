//! Convert the DLL's world coordinates using the same transform as the active camera.
use std::ffi::c_void;

use anyhow::{Context, Result};
use oh_scriptcore::debug_frame::{DebugLineV1, VisitDebugFrameV1, VISIT_DEBUG_FRAME_V1};
use oh_ui::lot_data::viewer::OpenLot;

pub(super) fn load(library: &libloading::Library) -> Result<VisitDebugFrameV1> {
    // SAFETY: this versioned callback takes one synchronous sink and its context.
    Ok(
        *unsafe { library.get::<VisitDebugFrameV1>(VISIT_DEBUG_FRAME_V1) }
            .context("find the debug scene overlay visitor")?,
    )
}

type Segment = ([[f32; 3]; 2], u32);

struct Overlay<'a> {
    lot: &'a OpenLot,
    lines: Vec<Segment>,
}

extern "system" fn receive(context: *mut c_void, line: DebugLineV1) {
    // SAFETY: read lends a unique Overlay for the synchronous, serial visit.
    let overlay = unsafe { &mut *context.cast::<Overlay<'_>>() };
    let [Some(a), Some(b)] =
        [line.start, line.end].map(|point| overlay.lot.particle_position(point, false))
    else {
        return;
    };
    overlay.lines.push(([a, b], line.color));
}

pub(super) fn read(visit: VisitDebugFrameV1, lot: &OpenLot) -> Vec<Segment> {
    let mut overlay = Overlay {
        lot,
        lines: Vec::new(),
    };
    visit(receive, std::ptr::from_mut(&mut overlay).cast());
    overlay.lines
}
