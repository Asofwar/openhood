//! The DLL owns decoded pixels, never an application's wgpu handle or allocation.
use super::Frame;
#[cfg(native_stubs)]
use super::{capture, recorder};
use crate::recording_frame::ReadSceneV1;
use std::{
    ffi::c_void,
    sync::{Arc, Mutex, RwLock},
};

static READER: RwLock<Option<ReadSceneV1>> = RwLock::new(None);
static PIXELS: Mutex<Option<Arc<Frame>>> = Mutex::new(None);

unsafe fn copy(width: u32, height: u32, bytes: *const u8, length: usize) -> Option<Arc<Frame>> {
    if bytes.is_null()
        || length == 0
        || length > isize::MAX as usize
        || (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)?
            != length
    {
        return None;
    }
    // SAFETY: the shared reader contract lends the complete image for this call.
    let rgba = unsafe { std::slice::from_raw_parts(bytes, length) }.to_vec();
    Some(Arc::new(Frame {
        width,
        height,
        rgba,
    }))
}

unsafe extern "system" fn receive(
    context: *mut c_void,
    width: u32,
    height: u32,
    data: *const u8,
    len: usize,
) -> i32 {
    // SAFETY: scene_frame supplies its own exclusive slot as callback context.
    let Some(slot) = (unsafe { context.cast::<Option<Arc<Frame>>>().as_mut() }) else {
        return 0;
    };
    *slot = unsafe { copy(width, height, data, len) };
    i32::from(slot.is_some())
}

/// One readback per displayed scene, regardless of the number of pixel consumers.
pub(crate) fn scene_frame() -> Option<Arc<Frame>> {
    let source = READER.read().ok()?;
    let read = (*source)?;
    let mut pixels = PIXELS.lock().ok()?;
    if pixels.is_none() {
        let mut next: Option<Arc<Frame>> = None;
        if read(receive, std::ptr::from_mut(&mut next).cast()) != 1 {
            return None;
        }
        *pixels = next;
    }
    pixels.clone()
}

#[cfg(native_stubs)]
#[no_mangle]
pub extern "system" fn oh_set_scene_reader_v1(reader: Option<ReadSceneV1>) -> i32 {
    let Ok(mut source) = READER.write() else {
        return 0;
    };
    if reader.is_some() && source.is_some() {
        return 0;
    }
    *source = reader;
    PIXELS.lock().unwrap_or_else(|e| e.into_inner()).take();
    let mut state = recorder();
    state.attach(reader.is_some());
    let next = state.requests.next;
    state.requests = super::Requests {
        next,
        ..Default::default()
    };
    state.settings = reader.map(|_| super::profile::Settings::current());
    1
}

#[cfg(native_stubs)]
#[no_mangle]
pub extern "system" fn oh_present_recording_scene_v1(has_ui: u8) {
    PIXELS.lock().unwrap_or_else(|e| e.into_inner()).take();
    let (paths, sample) = {
        let mut state = recorder();
        (
            state.requests.scene(has_ui != 0),
            state.sample(false, has_ui != 0),
        )
    };
    if !paths.is_empty() || sample.is_some() {
        capture(paths, sample, scene_frame());
    }
}

#[cfg(native_stubs)]
#[no_mangle]
pub extern "system" fn oh_request_recording_viewport_v1() -> u64 {
    let mut state = recorder();
    let sample = state.sample(true, true);
    state.requests.request_viewport(sample)
}

#[cfg(native_stubs)]
#[no_mangle]
pub unsafe extern "system" fn oh_submit_recording_viewport_v1(
    ticket: u64,
    width: u32,
    height: u32,
    data: *const u8,
    len: usize,
) {
    let pending = recorder().requests.complete(ticket);
    if let Some((paths, sample)) = pending {
        // SAFETY: the view is pinned by the window for the duration of this callback.
        capture(paths, sample, unsafe { copy(width, height, data, len) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frame_copy_rejects_invalid_dimensions_and_owns_the_pixel_data() {
        let mut source = vec![7; 24];
        // SAFETY: the source holds the claimed length and remains live here.
        let frame = unsafe { copy(3, 2, source.as_ptr(), source.len()) }.unwrap();
        source.fill(0);
        assert_eq!(frame.rgba, [7; 24]);
        // SAFETY: size checks reject this input before reading from its pointer.
        assert!(unsafe { copy(u32::MAX, u32::MAX, source.as_ptr(), 24) }.is_none());
        assert!(unsafe { copy(1, 1, std::ptr::null(), 4) }.is_none());
    }
}
