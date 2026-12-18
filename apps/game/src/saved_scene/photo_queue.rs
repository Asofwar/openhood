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

/// Live frames a photo waits for a model of its subjects. A Sim that has
/// just reached the active lot gets its model on a later frame, while the
/// original game always has one to frame.
const WAIT_FRAMES: u32 = 300;

/// Photos whose subjects have no model on the active lot yet, in arrival
/// order, each with the live frames it may still wait.
pub(super) struct Waiting<R>(Vec<(Request, R, u32)>);

impl<R> Default for Waiting<R> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<R> Waiting<R> {
    /// Returns the request when it is to be captured at once.
    pub(super) fn offer(
        &mut self,
        request: Request,
        reply: R,
        ready: bool,
    ) -> Option<(Request, R)> {
        if ready {
            return Some((request, reply));
        }
        self.0.push((request, reply, WAIT_FRAMES));
        None
    }

    /// After a live frame: the requests to capture now. Those are the ones
    /// with a model, and the ones out of frames, which report the absence.
    pub(super) fn after_frame(&mut self, ready: impl Fn(&[u64]) -> bool) -> Vec<(Request, R)> {
        let mut due = Vec::new();
        for (request, reply, frames) in std::mem::take(&mut self.0) {
            if frames <= 1 || ready(&request.subjects) {
                due.push((request, reply));
            } else {
                self.0.push((request, reply, frames - 1));
            }
        }
        due
    }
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

    fn request(subject: u64) -> Request {
        Request {
            style: 0,
            subjects: vec![subject],
        }
    }

    #[test]
    fn a_photo_with_a_resident_subject_is_captured_at_once() {
        let mut waiting = Waiting::default();
        let (now, reply) = waiting.offer(request(7), 'a', true).unwrap();
        assert_eq!((now.subjects, reply), (vec![7], 'a'));
        assert!(waiting.after_frame(|_| true).is_empty());
    }

    #[test]
    fn a_photo_waits_for_the_frame_that_brings_its_subject() {
        let mut waiting = Waiting::default();
        assert!(waiting.offer(request(7), 'a', false).is_none());
        assert!(waiting.offer(request(8), 'b', false).is_none());
        assert!(waiting.after_frame(|_| false).is_empty());
        let due = waiting.after_frame(|subjects| subjects == [8]);
        assert_eq!(due.len(), 1);
        assert_eq!((due[0].0.subjects.clone(), due[0].1), (vec![8], 'b'));
        let due = waiting.after_frame(|_| true);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].1, 'a');
        assert!(waiting.after_frame(|_| true).is_empty());
    }

    #[test]
    fn a_photo_stops_waiting_after_the_frame_budget() {
        let mut waiting = Waiting::default();
        assert!(waiting.offer(request(7), 'a', false).is_none());
        for _ in 1..WAIT_FRAMES {
            assert!(waiting.after_frame(|_| false).is_empty());
        }
        let due = waiting.after_frame(|_| false);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].1, 'a');
        assert!(waiting.after_frame(|_| false).is_empty());
    }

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
