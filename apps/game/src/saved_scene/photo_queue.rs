//! Queue a photo on the thread that owns the active renderer.

use super::{SceneRequest, REQUESTS};
use anyhow::{ensure, Context, Result};
use oh_scriptcore::photo_frame::PHOTO_BYTES;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc;

pub(super) struct Request {
    pub style: u32,
    pub subjects: Vec<u64>,
}

fn submit(request: Request) -> Result<Vec<u8>> {
    let sender = REQUESTS
        .lock()
        .ok()
        .and_then(|active| active.as_ref().map(|r| r.sender.clone()))
        .context("saved renderer unavailable for a memory photo")?;
    let (reply, result) = mpsc::channel();
    sender
        .send(SceneRequest::Photo(request, reply))
        .context("submit photo")?;
    let image = result.recv().context("receive photo")??;
    ensure!(image.len() == PHOTO_BYTES, "unexpected photo dimensions");
    Ok(image)
}

/// # Safety
/// The caller guarantees a readable list of `count` subject IDs and a
/// writable buffer of `size` bytes. Both expire when this function returns.
pub(super) unsafe extern "system" fn capture(
    style: u32,
    subjects: *const u64,
    count: usize,
    rgba: *mut u8,
    size: usize,
) -> i32 {
    if size != PHOTO_BYTES
        || rgba.is_null()
        || count > isize::MAX as usize / std::mem::size_of::<u64>()
        || (count != 0 && (subjects.is_null() || !subjects.is_aligned()))
    {
        return 0;
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        let subjects = if count == 0 {
            Vec::new()
        } else {
            // SAFETY: The script worker owns this array for the call.
            unsafe { std::slice::from_raw_parts(subjects, count) }.to_vec()
        };
        submit(Request { style, subjects })
    }));
    match result {
        Ok(Ok(bytes)) => {
            // SAFETY: The owned reply has exactly `size` bytes and is
            // independent of the caller's output allocation.
            unsafe { rgba.copy_from_nonoverlapping(bytes.as_ptr(), size) };
            1
        }
        Ok(Err(error)) => {
            use std::io::Write;
            let _ = writeln!(std::io::stderr().lock(), "Photo capture failed: {error:#}");
            0
        }
        Err(_) => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_wrong_size_or_null_subject_before_accessing_the_renderer() {
        let mut bytes = vec![0x33; PHOTO_BYTES];
        let ptr = bytes.as_mut_ptr();
        // SAFETY: Malformed lengths and null pointers are checked before use.
        unsafe {
            assert_eq!(capture(0, std::ptr::null(), 0, ptr, PHOTO_BYTES - 1), 0);
            assert_eq!(capture(0, std::ptr::null(), 1, ptr, PHOTO_BYTES), 0);
            assert_eq!(
                capture(0, std::ptr::null(), 0, std::ptr::null_mut(), PHOTO_BYTES),
                0
            );
        }
        assert!(bytes.iter().all(|&b| b == 0x33));
    }
}
