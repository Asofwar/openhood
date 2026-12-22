//! Queue a photo on the thread that owns the active renderer.

use super::{SceneRequest, REQUESTS};
use anyhow::{ensure, Context, Result};
use oh_scriptcore::photo_frame::{PHOTO_BYTES, PHOTO_WAIT_ABORTED, PHOTO_WAIT_EXPIRED};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc;

pub(super) struct Request {
    /// The lot to photograph, chosen by the scene worker with [`photo_lot`].
    pub lot: u64,
    pub style: u32,
    pub subjects: Vec<u64>,
}

/// The scripts ask for a photo only of a Sim on their active lot, which
/// follows the camera and need not be the `home` lot the window draws.
pub(super) fn photo_lot(script: Option<u64>, home: u64, known: impl Fn(u64) -> bool) -> u64 {
    script.filter(|&lot| known(lot)).unwrap_or(home)
}

/// Live frames of its lot a photo waits for a model of its subjects.
/// A Sim that has just reached the lot gets its model on a later
/// frame, while the original game always has one to frame. The number is an
/// OpenHood allowance and not a value of the original: one frame was
/// observed, and a model still being built takes more.
const WAIT_FRAMES: u32 = 300;

/// The wait on a lot with nothing left to load: a Sim hidden in a building
/// never gets a model there. The original tries a photo 16 times at most.
const SETTLED_FRAMES: u32 = 16;

/// What a drawn frame knows of the models its lot still loads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Models {
    /// The window's lot, photographed as the player sees it.
    Unknown,
    Loading,
    Settled,
}

/// Why a photo left the wait without a capture.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum WaitEnded {
    /// No model arrived within [`WAIT_FRAMES`] or [`SETTLED_FRAMES`].
    Expired,
    /// Frames stopped: one failed, or the scene is being detached.
    Aborted,
}

impl WaitEnded {
    fn status(self) -> i32 {
        match self {
            Self::Expired => PHOTO_WAIT_EXPIRED,
            Self::Aborted => PHOTO_WAIT_ABORTED,
        }
    }
}

impl std::fmt::Display for WaitEnded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Expired => f.write_str("no model of the subjects arrived in time"),
            Self::Aborted => f.write_str("frames stopped while the photo waited for a model"),
        }
    }
}

impl std::error::Error for WaitEnded {}

/// What a frame did to the waiting photos, each list in arrival order.
pub(super) struct Released<R> {
    /// A model arrived: capture now.
    pub capture: Vec<(Request, R)>,
    /// Out of frames: answer [`WaitEnded::Expired`].
    pub expired: Vec<(Request, R)>,
}

/// Photos whose subjects have no model on their lot yet, in arrival
/// order, each with the live frames it may still wait. A photo that needs
/// no wait is captured at once and may overtake the waiting ones.
///
/// A waiting photo blocks its script worker and, through it, the detach of
/// the scene. Whoever stops the frames must therefore [`Self::abandon`] or
/// [`Self::close`] the queue.
pub(super) struct Waiting<R> {
    queue: Vec<(Request, R, u32)>,
    closed: bool,
}

impl<R> Default for Waiting<R> {
    fn default() -> Self {
        Self {
            queue: Vec::new(),
            closed: false,
        }
    }
}

impl<R> Waiting<R> {
    /// Returns the request when it is to be captured at once: it is ready,
    /// or the queue is closed.
    pub(super) fn offer(
        &mut self,
        request: Request,
        reply: R,
        ready: bool,
    ) -> Option<(Request, R)> {
        if ready || self.closed {
            return Some((request, reply));
        }
        self.queue.push((request, reply, WAIT_FRAMES));
        None
    }

    /// The lots of waiting photos that the frames of `home` do not draw.
    pub(super) fn other_lots(&self, home: u64) -> Vec<u64> {
        let mut lots: Vec<_> = self
            .queue
            .iter()
            .map(|(request, ..)| request.lot)
            .filter(|&lot| lot != home)
            .collect();
        lots.sort_unstable();
        lots.dedup();
        lots
    }

    /// After a drawn live frame of `lot`. While the lot still loads its
    /// models a photo with a ready subject waits on, but its last frame
    /// captures what there is.
    pub(super) fn after_frame(
        &mut self,
        lot: u64,
        models: Models,
        ready: impl Fn(&[u64]) -> bool,
    ) -> Released<R> {
        let mut released = Released {
            capture: Vec::new(),
            expired: Vec::new(),
        };
        for (request, reply, frames) in std::mem::take(&mut self.queue) {
            let left = match models {
                Models::Settled => frames.min(SETTLED_FRAMES),
                _ => frames,
            };
            if request.lot != lot {
                self.queue.push((request, reply, frames));
            } else if (models != Models::Loading || frames <= 1) && ready(&request.subjects) {
                released.capture.push((request, reply));
            } else if left <= 1 {
                released.expired.push((request, reply));
            } else {
                self.queue.push((request, reply, left - 1));
            }
        }
        released
    }

    /// Releases every waiting photo, to be answered [`WaitEnded::Aborted`].
    pub(super) fn abandon(&mut self) -> Vec<(Request, R)> {
        let waiting = std::mem::take(&mut self.queue);
        waiting
            .into_iter()
            .map(|(request, reply, _)| (request, reply))
            .collect()
    }

    /// [`Self::abandon`] for the photos of one lot.
    pub(super) fn abandon_lot(&mut self, lot: u64) -> Vec<(Request, R)> {
        let (gone, kept) = std::mem::take(&mut self.queue)
            .into_iter()
            .partition(|(request, ..)| request.lot == lot);
        self.queue = kept;
        let gone: Vec<(Request, R, u32)> = gone;
        gone.into_iter()
            .map(|(request, reply, _)| (request, reply))
            .collect()
    }

    /// [`Self::abandon`], and no later photo waits.
    pub(super) fn close(&mut self) -> Vec<(Request, R)> {
        self.closed = true;
        self.abandon()
    }
}

/// A request no frame can help: the capture refuses it whatever arrives.
pub(super) fn cannot_wait(request: &Request) -> bool {
    request.style != 0 || request.subjects.is_empty()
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
        submit(Request {
            lot: 0,
            style,
            subjects,
        })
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
            error
                .downcast_ref()
                .map_or(0, |ended: &WaitEnded| ended.status())
        }
        Err(_) => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: u64 = 0x20;

    fn request(subject: u64) -> Request {
        on_lot(HOME, subject)
    }

    fn on_lot(lot: u64, subject: u64) -> Request {
        Request {
            lot,
            style: 0,
            subjects: vec![subject],
        }
    }

    fn replies<R: Copy>(list: &[(Request, R)]) -> Vec<R> {
        list.iter().map(|(_, reply)| *reply).collect()
    }

    #[test]
    fn a_photo_with_a_resident_subject_is_captured_at_once() {
        let mut waiting = Waiting::default();
        let (now, reply) = waiting.offer(request(7), 'a', true).unwrap();
        assert_eq!((now.subjects, reply), (vec![7], 'a'));
        let released = waiting.after_frame(HOME, Models::Unknown, |_| true);
        assert!(released.capture.is_empty() && released.expired.is_empty());
    }

    #[test]
    fn a_photo_waits_for_the_frame_that_brings_its_subject() {
        let mut waiting = Waiting::default();
        assert!(waiting.offer(request(7), 'a', false).is_none());
        assert!(waiting.offer(request(8), 'b', false).is_none());
        assert!(waiting
            .after_frame(HOME, Models::Unknown, |_| false)
            .capture
            .is_empty());
        let released = waiting.after_frame(HOME, Models::Unknown, |subjects| subjects == [8]);
        assert_eq!(replies(&released.capture), ['b']);
        assert_eq!(released.capture[0].0.subjects, [8]);
        assert!(released.expired.is_empty());
        assert_eq!(
            replies(&waiting.after_frame(HOME, Models::Unknown, |_| true).capture),
            ['a']
        );
        assert!(waiting
            .after_frame(HOME, Models::Unknown, |_| true)
            .capture
            .is_empty());
    }

    #[test]
    fn a_photo_out_of_frames_expires_without_a_capture() {
        let mut waiting = Waiting::default();
        assert!(waiting.offer(request(7), 'a', false).is_none());
        for _ in 1..WAIT_FRAMES {
            let released = waiting.after_frame(HOME, Models::Unknown, |_| false);
            assert!(released.capture.is_empty() && released.expired.is_empty());
        }
        let released = waiting.after_frame(HOME, Models::Unknown, |_| false);
        assert!(released.capture.is_empty());
        assert_eq!(replies(&released.expired), ['a']);
        assert!(waiting
            .after_frame(HOME, Models::Unknown, |_| false)
            .expired
            .is_empty());
    }

    #[test]
    fn stopped_frames_release_every_waiting_photo_and_a_closed_queue_parks_none() {
        let mut waiting = Waiting::default();
        assert!(waiting.offer(request(7), 'a', false).is_none());
        assert!(waiting.offer(request(8), 'b', false).is_none());
        assert_eq!(replies(&waiting.abandon()), ['a', 'b']);
        assert!(waiting.abandon().is_empty());
        // A failed frame abandons, and later photos may wait again.
        assert!(waiting.offer(request(9), 'c', false).is_none());
        assert_eq!(replies(&waiting.close()), ['c']);
        // Detach closes: nothing may block the script worker any more.
        assert_eq!(waiting.offer(request(10), 'd', false).unwrap().1, 'd');
        assert!(waiting.close().is_empty());
    }

    #[test]
    fn a_photo_waits_for_frames_of_its_own_lot() {
        let mut waiting = Waiting::default();
        assert!(waiting.offer(on_lot(5, 7), 'a', false).is_none());
        assert!(waiting.offer(request(7), 'b', false).is_none());
        assert!(waiting.offer(on_lot(5, 8), 'c', false).is_none());
        assert_eq!(waiting.other_lots(HOME), [5]);
        for _ in 0..WAIT_FRAMES {
            let released = waiting.after_frame(5, Models::Loading, |_| false);
            assert!(released.capture.is_empty());
        }
        assert!(waiting.other_lots(HOME).is_empty());
        assert_eq!(
            replies(&waiting.after_frame(HOME, Models::Unknown, |_| true).capture),
            ['b']
        );
    }

    #[test]
    fn a_lot_still_loading_is_photographed_when_it_settles_or_the_wait_ends() {
        let mut waiting = Waiting::default();
        assert!(waiting.offer(on_lot(5, 7), 'a', false).is_none());
        assert!(waiting
            .after_frame(5, Models::Loading, |_| true)
            .capture
            .is_empty());
        assert_eq!(
            replies(&waiting.after_frame(5, Models::Settled, |_| true).capture),
            ['a']
        );
        assert!(waiting.offer(on_lot(5, 7), 'b', false).is_none());
        for _ in 1..WAIT_FRAMES {
            assert!(waiting
                .after_frame(5, Models::Loading, |_| true)
                .capture
                .is_empty());
        }
        let last = waiting.after_frame(5, Models::Loading, |_| true);
        assert_eq!(replies(&last.capture), ['b']);
        assert!(last.expired.is_empty());
    }

    #[test]
    fn a_settled_lot_without_the_subject_is_not_drawn_for_the_whole_wait() {
        let mut waiting = Waiting::default();
        assert!(waiting.offer(on_lot(5, 7), 'a', false).is_none());
        for _ in 1..SETTLED_FRAMES {
            let released = waiting.after_frame(5, Models::Settled, |_| false);
            assert!(released.expired.is_empty());
        }
        let last = waiting.after_frame(5, Models::Settled, |_| false);
        assert_eq!(replies(&last.expired), ['a']);
    }

    #[test]
    fn a_lot_that_cannot_be_drawn_releases_only_its_own_photos() {
        let mut waiting = Waiting::default();
        assert!(waiting.offer(on_lot(5, 7), 'a', false).is_none());
        assert!(waiting.offer(request(7), 'b', false).is_none());
        assert_eq!(replies(&waiting.abandon_lot(5)), ['a']);
        assert_eq!(replies(&waiting.abandon()), ['b']);
    }

    #[test]
    fn a_photo_is_taken_on_the_lot_the_script_made_active() {
        let known = |lot| [HOME, 5].contains(&lot);
        assert_eq!(photo_lot(Some(5), HOME, known), 5);
        // No active lot, or one the saved world does not hold.
        assert_eq!(photo_lot(None, HOME, known), HOME);
        assert_eq!(photo_lot(Some(0), HOME, known), HOME);
        assert_eq!(photo_lot(Some(u64::MAX), HOME, known), HOME);
    }

    #[test]
    fn a_request_no_frame_can_help_does_not_wait() {
        assert!(!cannot_wait(&request(7)));
        assert!(cannot_wait(&Request {
            lot: HOME,
            style: 1,
            subjects: vec![7],
        }));
        assert!(cannot_wait(&Request {
            lot: HOME,
            style: 0,
            subjects: Vec::new(),
        }));
    }

    #[test]
    fn an_ended_wait_reaches_the_script_side_as_its_own_status() {
        let status = |ended: WaitEnded| {
            let error = anyhow::Error::new(ended).context("receive photo");
            error
                .downcast_ref()
                .map_or(0, |ended: &WaitEnded| ended.status())
        };
        assert_eq!(status(WaitEnded::Expired), PHOTO_WAIT_EXPIRED);
        assert_eq!(status(WaitEnded::Aborted), PHOTO_WAIT_ABORTED);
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
