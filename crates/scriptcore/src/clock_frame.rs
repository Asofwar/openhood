//! Borrowed snapshot of the bones that clocks, transform channels and the clips
//! of held objects move.
use std::ffi::c_void;

/// A single animated bone evaluated for the frame's stock world time.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ClockTrackV1 {
    pub guid: u64,
    pub rig_instance: u64,
    pub rig_group: u32,
    pub bone: u32,
    /// Local-space quaternion, XYZW.
    pub rotation: [f32; 4],
}

pub type ClockSinkV1 = extern "system" fn(*mut c_void, *const ClockTrackV1);
pub type VisitClockFrameV1 = extern "system" fn(u64, f32, Option<ClockSinkV1>, *mut c_void) -> i32;

/// Local position in the same rig and hash space as the clock stream.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct PositionV1 {
    pub guid: u64,
    pub rig_instance: u64,
    pub rig_group: u32,
    pub bone: u32,
    pub translation: [f32; 3],
}
pub type PositionSinkV1 = extern "system" fn(*mut c_void, *const PositionV1);
pub type VisitPositionFrameV1 = extern "system" fn(u64, Option<PositionSinkV1>, *mut c_void) -> i32;

#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_saved_visit_position_frame_v1(
    lot: u64,
    sink: Option<PositionSinkV1>,
    context: *mut c_void,
) -> i32 {
    let Some(sink) = sink else { return -1 };
    let Some(changes) = crate::saved_native_reader::component_queries::transform::frame(lot) else {
        return -1;
    };
    let Ok(count) = i32::try_from(changes.len()) else {
        return -1;
    };
    for change in &changes {
        sink(context, change)
    }
    count
}

/// Delivers a stable snapshot and releases the reader lock before invoking the visitor.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_saved_visit_clock_frame_v1(
    lot: u64,
    world_seconds: f32,
    sink: Option<ClockSinkV1>,
    context: *mut c_void,
) -> i32 {
    let Some(sink) = sink else { return -1 };
    if lot == 0 || !world_seconds.is_finite() || world_seconds.abs() >= 86_400.0 {
        return -1;
    }
    let Some(tracks) = crate::saved_native_reader::clock_frame(lot, world_seconds) else {
        return -1;
    };
    let Ok(count) = i32::try_from(tracks.len()) else {
        return -1;
    };
    for track in &tracks {
        sink(context, track);
    }
    count
}
