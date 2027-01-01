//! Queue a photo on the thread that owns the active renderer.

use super::{SceneRequest, REQUESTS};
use anyhow::{ensure, Context, Result};
use oh_scriptcore::photo_frame::{PHOTO_BYTES, PHOTO_WAIT_ABORTED, PHOTO_WAIT_EXPIRED};
use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub(super) struct Request {
    /// The scripts' active lot when they asked, or zero. They ask only for a
    /// Sim on it. It follows the camera, so it need not be the window's lot.
    pub lot: u64,
    pub style: u32,
    pub subjects: Vec<u64>,
}

/// Live frames of its lot a photo waits for a model of its subjects.
/// A Sim that has just reached the lot gets its model on a later
/// frame, while the original game always has one to frame. The number is an
/// OpenHood allowance and not a value of the original: one frame was
/// observed, and a model still being built takes more.
const WAIT_FRAMES: u32 = 300;

/// The same wait on a lot outside the window that is open and loads the
/// models of its objects. Until it is open no frame counts.
const LOAD_FRAMES: u32 = 1800;

/// The wait on a lot with nothing left to load, and the frames a lot with a
/// ready subject may still load before it is photographed as it is. The
/// original too takes its picture after 16 tries, loaded or not.
const TRIES: u32 = 16;

/// How long the frames of a photo do not count while the model of its subject
/// is being built away from them. This is an OpenHood allowance too: a model
/// takes a second or two, and those begun before it are finished first. After
/// that the frames count as if nothing was on its way.
const MODEL_WAIT: Duration = Duration::from_secs(15);

/// Live frames an unrequested lot stays open after its last photo, so that
/// the next memory on it does not open it again. One lot at most is kept.
const KEEP_FRAMES: u32 = 3600;

/// What a drawn frame knows of the models its lot still loads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Models {
    /// The window's lot, photographed as the player sees it.
    Unknown,
    /// The lot itself is not open yet. Such frames show no model whatever the
    /// photo does, so they count neither as its tries nor to any limit.
    Opening,
    /// Some rooms have no light of their own yet and show the default one.
    /// The light comes within frames whatever the models do, so a photo waits
    /// for it beyond [`TRIES`].
    Unlit,
    Loading,
    /// Nothing is being read, but the frame lacked objects, mostly because the
    /// memory had no room. They may never come, so a photo waits for them no
    /// longer than its tries.
    Waiting,
    Settled,
}

impl Models {
    /// The live frames a photo waits for a subject in all.
    fn limit(self) -> u32 {
        match self {
            Self::Opening => u32::MAX,
            Self::Unknown => WAIT_FRAMES,
            Self::Unlit | Self::Loading => LOAD_FRAMES,
            Self::Waiting | Self::Settled => TRIES,
        }
    }

    /// The live frame on which a photo with a ready subject is taken.
    fn patience(self) -> u32 {
        match self {
            Self::Opening | Self::Unlit => self.limit(),
            Self::Loading | Self::Waiting => TRIES,
            Self::Unknown | Self::Settled => 0,
        }
    }
}

/// One try of a photo on the window's lot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Try {
    /// Its number, from one.
    Number(u32),
    /// No later frame can help: the picture is taken as it is.
    Last,
}

impl Try {
    /// Whether the picture is taken although its frame knew `models`.
    pub(super) fn takes(self, models: Models) -> bool {
        match self {
            Self::Number(number) => number >= models.patience(),
            Self::Last => true,
        }
    }
}

/// What a try of a photo gave.
pub(super) enum Shot<V> {
    Taken(Vec<u8>),
    /// Something in its view still loads: what the next try needs.
    Again(V),
}

impl<V> Shot<V> {
    /// The picture of [`Try::Last`].
    pub(super) fn taken(self) -> Result<Vec<u8>> {
        match self {
            Self::Taken(pixels) => Ok(pixels),
            Self::Again(_) => anyhow::bail!("the last try of a photo took no picture"),
        }
    }
}

/// What a drawn frame knows of the subjects of a photo.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Arrival {
    Ready,
    /// No subject has a model yet, but the lot has asked for one.
    Coming,
    Absent,
}

/// Why a photo left the wait without a capture.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum WaitEnded {
    /// No model arrived within [`Models::limit`].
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
/// order, each with the live frames it has waited and the time when its model
/// was first on the way. A photo that needs no wait is captured at once and
/// may overtake the waiting ones.
///
/// A waiting photo blocks its script worker and, through it, the detach of
/// the scene. Whoever stops the frames must therefore [`Self::abandon`] or
/// [`Self::close`] the queue.
pub(super) struct Waiting<R> {
    queue: Vec<(Request, R, Waited)>,
    closed: bool,
}

#[derive(Clone, Copy, Default)]
struct Waited {
    frames: u32,
    coming: Option<Instant>,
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
        self.queue.push((request, reply, Waited::default()));
        None
    }

    /// The Sims that the waiting photos are of.
    pub(super) fn subjects(&self) -> Vec<u64> {
        let photos = self.queue.iter();
        photos
            .flat_map(|(request, ..)| request.subjects.iter().copied())
            .collect()
    }

    /// The lot of the first waiting photo that the frames of `home` do not
    /// draw. Lots take turns, so a frame never draws more than one of them.
    fn other_lot(&self, home: u64) -> Option<u64> {
        let mut lots = self.queue.iter().map(|(request, ..)| request.lot);
        lots.find(|&lot| lot != home)
    }

    /// After a drawn live frame of `lot`. While the lot still loads its
    /// models or its light a photo with a ready subject waits on, but not
    /// beyond [`Models::patience`]. For [`MODEL_WAIT`] a frame without a
    /// subject costs nothing while the model is on its way.
    pub(super) fn after_frame_at(
        &mut self,
        now: Instant,
        lot: u64,
        models: Models,
        subject: impl Fn(&[u64]) -> Arrival,
    ) -> Released<R> {
        let mut released = Released {
            capture: Vec::new(),
            expired: Vec::new(),
        };
        if models == Models::Opening {
            return released;
        }
        for (request, reply, mut waited) in std::mem::take(&mut self.queue) {
            if request.lot != lot {
                self.queue.push((request, reply, waited));
                continue;
            }
            let subject = subject(&request.subjects);
            if subject == Arrival::Coming {
                let since = *waited.coming.get_or_insert(now);
                if now.saturating_duration_since(since) < MODEL_WAIT {
                    self.queue.push((request, reply, waited));
                    continue;
                }
            }
            waited.frames += 1;
            if waited.frames >= models.patience() && subject == Arrival::Ready {
                released.capture.push((request, reply));
            } else if waited.frames >= models.limit() {
                released.expired.push((request, reply));
            } else {
                self.queue.push((request, reply, waited));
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
        let gone: Vec<(Request, R, Waited)> = gone;
        gone.into_iter()
            .map(|(request, reply, _)| (request, reply))
            .collect()
    }

    /// [`Self::abandon`], and no later photo waits.
    pub(super) fn close(&mut self) -> Vec<(Request, R)> {
        self.closed = true;
        self.abandon()
    }

    pub(super) fn is_closed(&self) -> bool {
        self.closed
    }
}

type Reply = mpsc::Sender<Result<Vec<u8>>>;

/// Photos of the window's lot whose first try lacked something that its own
/// camera needs, in arrival order, each with the number of its next try. They
/// have their camera and need no subject any more, so none of them expires.
/// Like those of [`Waiting`] they block their script workers: whoever stops
/// the frames must [`Self::finish`] them.
pub(super) struct Begun<V>(VecDeque<(Request, Reply, V, u32)>);

impl<V> Default for Begun<V> {
    fn default() -> Self {
        Self(VecDeque::new())
    }
}

impl<V> Begun<V> {
    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn subjects(&self) -> impl Iterator<Item = u64> + '_ {
        let photos = self.0.iter();
        photos.flat_map(|(request, ..)| request.subjects.iter().copied())
    }

    /// The first try. Without later `frames` of its lot it is the last one.
    pub(super) fn begin(
        &mut self,
        (request, reply): (Request, Reply),
        frames: bool,
        shoot: impl FnOnce(&Request, Option<&V>, Try) -> Result<Shot<V>>,
    ) {
        let this = if frames { Try::Number(1) } else { Try::Last };
        match shoot(&request, None, this) {
            Ok(Shot::Again(next)) if frames => self.0.push_back((request, reply, next, 2)),
            shot => {
                let _ = reply.send(shot.and_then(Shot::taken));
            }
        }
    }

    /// After a drawn live frame of the lot: one try of the first photo, so
    /// that the window never draws more than one frame besides its own.
    pub(super) fn after_frame(
        &mut self,
        shoot: impl FnOnce(&Request, Option<&V>, Try) -> Result<Shot<V>>,
    ) {
        let Some((request, reply, begun, number)) = self.0.pop_front() else {
            return;
        };
        match shoot(&request, Some(&begun), Try::Number(number)) {
            Ok(Shot::Again(next)) => self.0.push_front((request, reply, next, number + 1)),
            shot => {
                let _ = reply.send(shot.and_then(Shot::taken));
            }
        }
    }

    /// Frames stop: every photo is taken as it is. Only one that cannot be
    /// drawn any more is answered [`WaitEnded::Aborted`].
    pub(super) fn finish(
        &mut self,
        mut shoot: impl FnMut(&Request, Option<&V>, Try) -> Result<Shot<V>>,
    ) {
        for (request, reply, begun, _) in std::mem::take(&mut self.0) {
            let shot = shoot(&request, Some(&begun), Try::Last).and_then(Shot::taken);
            let _ = reply.send(shot.map_err(|error| {
                anyhow::Error::new(WaitEnded::Aborted).context(format!("{error:#}"))
            }));
        }
    }
}

/// The renderer side of a lot that the window does not show.
pub(super) trait OtherLot {
    fn draw(&mut self, lot: u64) -> Result<Models>;
    fn subject(&self, lot: u64, subjects: &[u64]) -> Arrival;
    fn capture(&mut self, request: &Request) -> Result<Vec<u8>>;
    /// Why the subjects of an ended wait could not be framed.
    fn absent(&self, request: &Request) -> String;
    /// Closes a lot unless the scripts asked for its detail.
    fn close(&mut self, lot: u64);
}

/// The lot kept open after its last photo, and its remaining live frames.
#[derive(Default)]
pub(super) struct Kept(Option<(u64, u32)>);

impl Kept {
    /// Whether the lot closes with its photos. The scripts drop the detail of
    /// every lot without a household Sim again on each of its updates, which
    /// must not close a lot that a photo is loading.
    pub(super) fn holds(&self, lot: u64) -> bool {
        self.0.is_some_and(|(kept, _)| kept == lot)
    }
}

/// Before each live frame of `home`: draws the lot of the first photo waiting
/// elsewhere and answers the photos that are ready, or ages the kept lot.
pub(super) fn serve_other_lot(
    waiting: &mut Waiting<mpsc::Sender<Result<Vec<u8>>>>,
    kept: &mut Kept,
    home: u64,
    scene: &mut impl OtherLot,
) {
    let Some(lot) = waiting.other_lot(home) else {
        if let Some((lot, frames)) = kept.0.take() {
            if frames > 1 {
                kept.0 = Some((lot, frames - 1));
            } else {
                scene.close(lot);
            }
        }
        return;
    };
    if let Some((old, _)) = kept.0.take().filter(|&(old, _)| old != lot) {
        scene.close(old);
    }
    match scene.draw(lot) {
        Ok(models) => {
            kept.0 = Some((lot, KEEP_FRAMES));
            let released = waiting.after_frame_at(Instant::now(), lot, models, |subjects| {
                scene.subject(lot, subjects)
            });
            for (request, reply) in released.capture {
                let _ = reply.send(scene.capture(&request));
            }
            for (request, reply) in released.expired {
                let absent = scene.absent(&request);
                let _ = reply.send(Err(anyhow::Error::new(WaitEnded::Expired).context(absent)));
            }
        }
        Err(error) => {
            scene.close(lot);
            for (_, reply) in waiting.abandon_lot(lot) {
                let _ = reply.send(Err(anyhow::anyhow!(
                    "cannot draw photo lot {lot:016X}: {error:#}"
                )));
            }
        }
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
    lot: u64,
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
            lot,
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

    impl<R> Waiting<R> {
        /// A frame of a lot that builds no model.
        fn after_frame(
            &mut self,
            lot: u64,
            models: Models,
            ready: impl Fn(&[u64]) -> bool,
        ) -> Released<R> {
            self.after_frame_at(Instant::now(), lot, models, |subjects| {
                if ready(subjects) {
                    Arrival::Ready
                } else {
                    Arrival::Absent
                }
            })
        }
    }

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
        assert_eq!(waiting.other_lot(HOME), Some(5));
        for _ in 0..LOAD_FRAMES {
            let released = waiting.after_frame(5, Models::Loading, |_| false);
            assert!(released.capture.is_empty());
        }
        assert_eq!(waiting.other_lot(HOME), None);
        assert_eq!(
            replies(&waiting.after_frame(HOME, Models::Unknown, |_| true).capture),
            ['b']
        );
    }

    #[test]
    fn a_lot_still_loading_is_photographed_when_it_settles_or_after_its_tries() {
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
        for _ in 1..TRIES {
            assert!(waiting
                .after_frame(5, Models::Loading, |_| true)
                .capture
                .is_empty());
        }
        let last = waiting.after_frame(5, Models::Loading, |_| true);
        assert_eq!(replies(&last.capture), ['b']);
        assert!(last.expired.is_empty());
    }

    /// A try that sees `models`. What it hands on is the camera of the first.
    fn shoot(models: Models) -> impl Fn(&Request, Option<&u64>, Try) -> Result<Shot<u64>> {
        move |request, begun, this| {
            let camera = begun.copied().unwrap_or(request.subjects[0]);
            Ok(if this.takes(models) {
                Shot::Taken(vec![camera as u8])
            } else {
                Shot::Again(camera)
            })
        }
    }

    fn begin(begun: &mut Begun<u64>, subject: u64, models: Models) -> Answer {
        let (reply, answer) = mpsc::channel();
        begun.begin((request(subject), reply), true, shoot(models));
        answer
    }

    #[test]
    fn a_photo_in_the_window_waits_its_tries_for_what_its_camera_needs() {
        let mut begun = Begun::default();
        let settled = begin(&mut begun, 7, Models::Settled);
        assert_eq!(settled.try_recv().unwrap().unwrap(), [7]);
        assert!(begun.is_empty());
        for models in [Models::Loading, Models::Waiting] {
            let answer = begin(&mut begun, 7, models);
            for _ in 2..TRIES {
                begun.after_frame(shoot(models));
                assert!(answer.try_recv().is_err() && !begun.is_empty());
            }
            begun.after_frame(shoot(models));
            assert_eq!(answer.try_recv().unwrap().unwrap(), [7]);
            assert!(begun.is_empty());
        }
        let answer = begin(&mut begun, 7, Models::Loading);
        begun.after_frame(shoot(Models::Settled));
        assert_eq!(answer.try_recv().unwrap().unwrap(), [7]);
    }

    #[test]
    fn the_wait_for_a_subject_costs_a_photo_none_of_its_tries() {
        let mut waiting = Waiting::default();
        let (reply, answer) = mpsc::channel();
        assert!(waiting.offer(request(7), reply, false).is_none());
        for _ in 0..200 {
            let released = waiting.after_frame(HOME, Models::Unknown, |_| false);
            assert!(released.capture.is_empty() && released.expired.is_empty());
        }
        let mut released = waiting.after_frame(HOME, Models::Unknown, |_| true);
        let mut begun = Begun::default();
        let photo = released.capture.pop().unwrap();
        begun.begin(photo, true, shoot(Models::Loading));
        for _ in 2..TRIES {
            begun.after_frame(shoot(Models::Loading));
            assert!(answer.try_recv().is_err());
        }
        begun.after_frame(shoot(Models::Loading));
        assert_eq!(answer.try_recv().unwrap().unwrap(), [7]);
    }

    #[test]
    fn a_frame_gives_begun_photos_one_try_in_all() {
        let mut begun = Begun::default();
        let first = begin(&mut begun, 7, Models::Loading);
        let second = begin(&mut begun, 8, Models::Loading);
        assert_eq!(begun.subjects().collect::<Vec<_>>(), [7, 8]);
        begun.after_frame(shoot(Models::Settled));
        assert_eq!(first.try_recv().unwrap().unwrap(), [7]);
        assert!(second.try_recv().is_err());
        begun.after_frame(shoot(Models::Settled));
        assert_eq!(second.try_recv().unwrap().unwrap(), [8]);
    }

    #[test]
    fn stopped_frames_take_a_begun_photo_as_it_is() {
        let mut begun = Begun::default();
        let (reply, answer) = mpsc::channel();
        begun.begin((request(7), reply), false, shoot(Models::Loading));
        assert_eq!(answer.try_recv().unwrap().unwrap(), [7]);

        let answers = [7, 8].map(|guid| begin(&mut begun, guid, Models::Loading));
        begun.finish(shoot(Models::Loading));
        assert!(begun.is_empty());
        for (answer, guid) in answers.iter().zip([7, 8]) {
            assert_eq!(answer.try_recv().unwrap().unwrap(), [guid]);
        }
        let answer = begin(&mut begun, 7, Models::Loading);
        begun.finish(|_, _, _| anyhow::bail!("no lot"));
        let error = answer.try_recv().unwrap().unwrap_err();
        assert_eq!(error.downcast_ref(), Some(&WaitEnded::Aborted));
    }

    #[test]
    fn a_photo_waits_for_the_light_beyond_its_tries_but_not_for_ever() {
        let mut waiting = Waiting::default();
        assert!(waiting.offer(on_lot(5, 7), 'a', false).is_none());
        for _ in 0..TRIES {
            let released = waiting.after_frame(5, Models::Unlit, |_| true);
            assert!(released.capture.is_empty());
        }
        // The models had their tries meanwhile.
        let lit = waiting.after_frame(5, Models::Loading, |_| true);
        assert_eq!(replies(&lit.capture), ['a']);
        assert!(waiting.offer(on_lot(5, 7), 'b', false).is_none());
        for _ in 1..LOAD_FRAMES {
            let released = waiting.after_frame(5, Models::Unlit, |_| true);
            assert!(released.capture.is_empty());
        }
        let last = waiting.after_frame(5, Models::Unlit, |_| true);
        assert_eq!(replies(&last.capture), ['b']);
    }

    #[test]
    fn a_photo_waits_its_tries_for_objects_without_memory() {
        let mut waiting = Waiting::default();
        // Room was found: the photo is taken at once.
        assert!(waiting.offer(on_lot(5, 7), 'a', false).is_none());
        let released = waiting.after_frame(5, Models::Waiting, |_| true);
        assert!(released.capture.is_empty());
        let released = waiting.after_frame(5, Models::Settled, |_| true);
        assert_eq!(replies(&released.capture), ['a']);
        // No room in time: it is taken without them, or expires without a subject.
        for ready in [true, false] {
            assert!(waiting.offer(on_lot(5, 7), 'b', false).is_none());
            for _ in 1..TRIES {
                let released = waiting.after_frame(5, Models::Waiting, |_| ready);
                assert!(released.capture.is_empty() && released.expired.is_empty());
            }
            let last = waiting.after_frame(5, Models::Waiting, |_| ready);
            let (taken, none) = if ready {
                (last.capture, last.expired)
            } else {
                (last.expired, last.capture)
            };
            assert_eq!(replies(&taken), ['b']);
            assert!(none.is_empty());
        }
    }

    #[test]
    fn a_settled_lot_without_the_subject_is_not_drawn_for_the_whole_wait() {
        let mut waiting = Waiting::default();
        assert!(waiting.offer(on_lot(5, 7), 'a', false).is_none());
        for _ in 1..TRIES {
            let released = waiting.after_frame(5, Models::Settled, |_| false);
            assert!(released.expired.is_empty());
        }
        let last = waiting.after_frame(5, Models::Settled, |_| false);
        assert_eq!(replies(&last.expired), ['a']);
    }

    #[test]
    fn a_photo_does_not_run_out_of_frames_while_its_model_is_built() {
        let start = Instant::now();
        for (models, limit) in [(Models::Unknown, WAIT_FRAMES), (Models::Settled, TRIES)] {
            let mut waiting = Waiting::default();
            assert!(waiting.offer(request(7), 'a', false).is_none());
            let mut frame = |after: Duration, subject| {
                waiting.after_frame_at(start + after, HOME, models, |_| subject)
            };
            for _ in 0..limit * 2 {
                let released = frame(Duration::from_secs(2), Arrival::Coming);
                assert!(released.capture.is_empty() && released.expired.is_empty());
            }
            let released = frame(Duration::from_secs(3), Arrival::Ready);
            assert_eq!(replies(&released.capture), ['a']);
        }
    }

    #[test]
    fn a_model_that_never_comes_does_not_hold_the_photo() {
        let start = Instant::now();
        let mut waiting = Waiting::default();
        assert!(waiting.offer(request(7), 'a', false).is_none());
        let mut frame = |after: Duration| {
            waiting.after_frame_at(start + after, HOME, Models::Settled, |_| Arrival::Coming)
        };
        assert!(frame(Duration::ZERO).expired.is_empty());
        for _ in 1..TRIES {
            assert!(frame(MODEL_WAIT).expired.is_empty());
        }
        assert_eq!(replies(&frame(MODEL_WAIT).expired), ['a']);
    }

    #[test]
    fn a_lot_that_cannot_be_drawn_releases_only_its_own_photos() {
        let mut waiting = Waiting::default();
        assert!(waiting.offer(on_lot(5, 7), 'a', false).is_none());
        assert!(waiting.offer(request(7), 'b', false).is_none());
        assert_eq!(replies(&waiting.abandon_lot(5)), ['a']);
        assert_eq!(replies(&waiting.abandon()), ['b']);
    }

    /// A scene without a GPU that logs what it was asked to do.
    #[derive(Default)]
    struct Fake {
        models: Option<Models>,
        subject: bool,
        log: Vec<String>,
    }

    impl OtherLot for Fake {
        fn draw(&mut self, lot: u64) -> Result<Models> {
            self.log.push(format!("draw {lot}"));
            self.models.context("broken lot")
        }
        fn subject(&self, _: u64, _: &[u64]) -> Arrival {
            if self.subject {
                Arrival::Ready
            } else {
                Arrival::Absent
            }
        }
        fn capture(&mut self, request: &Request) -> Result<Vec<u8>> {
            self.log.push(format!("capture {}", request.lot));
            Ok(vec![1])
        }
        fn absent(&self, _: &Request) -> String {
            "nobody there".to_owned()
        }
        fn close(&mut self, lot: u64) {
            self.log.push(format!("close {lot}"));
        }
    }

    type Answer = mpsc::Receiver<Result<Vec<u8>>>;

    fn ask(waiting: &mut Waiting<mpsc::Sender<Result<Vec<u8>>>>, lot: u64) -> Answer {
        let (reply, answer) = mpsc::channel();
        assert!(waiting.offer(on_lot(lot, 7), reply, false).is_none());
        answer
    }

    #[test]
    fn a_photographed_lot_stays_open_for_a_bounded_time() {
        let (mut waiting, mut kept) = (Waiting::default(), Kept::default());
        let mut scene = Fake {
            models: Some(Models::Settled),
            subject: true,
            ..Fake::default()
        };
        let answer = ask(&mut waiting, 5);
        serve_other_lot(&mut waiting, &mut kept, HOME, &mut scene);
        assert_eq!(answer.recv().unwrap().unwrap(), [1]);
        assert!(kept.holds(5) && !kept.holds(6));
        for _ in 1..KEEP_FRAMES {
            serve_other_lot(&mut waiting, &mut kept, HOME, &mut scene);
        }
        assert_eq!(scene.log, ["draw 5", "capture 5"]);
        serve_other_lot(&mut waiting, &mut kept, HOME, &mut scene);
        serve_other_lot(&mut waiting, &mut kept, HOME, &mut scene);
        assert_eq!(scene.log, ["draw 5", "capture 5", "close 5"]);
        assert!(!kept.holds(5));
    }

    #[test]
    fn the_frames_of_an_opening_lot_cost_a_photo_nothing() {
        let (mut waiting, mut kept) = (Waiting::default(), Kept::default());
        let mut scene = Fake {
            models: Some(Models::Opening),
            subject: true,
            ..Fake::default()
        };
        let answer = ask(&mut waiting, 5);
        for _ in 0..LOAD_FRAMES * 2 {
            serve_other_lot(&mut waiting, &mut kept, HOME, &mut scene);
            assert!(
                kept.holds(5),
                "the scripts' eviction does not stop the load"
            );
        }
        assert!(answer.try_recv().is_err());
        // Open now, but the Sim arrives with the last frame that counts.
        scene.log.clear();
        scene.models = Some(Models::Loading);
        scene.subject = false;
        for _ in 1..LOAD_FRAMES {
            serve_other_lot(&mut waiting, &mut kept, HOME, &mut scene);
        }
        assert!(answer.try_recv().is_err());
        scene.subject = true;
        serve_other_lot(&mut waiting, &mut kept, HOME, &mut scene);
        assert_eq!(answer.recv().unwrap().unwrap(), [1]);
    }

    #[test]
    fn a_frame_draws_one_other_lot_and_keeps_only_the_last() {
        let (mut waiting, mut kept) = (Waiting::default(), Kept::default());
        let mut scene = Fake {
            models: Some(Models::Settled),
            subject: true,
            ..Fake::default()
        };
        let answers = [ask(&mut waiting, 6), ask(&mut waiting, 5)];
        serve_other_lot(&mut waiting, &mut kept, HOME, &mut scene);
        assert_eq!(scene.log, ["draw 6", "capture 6"]);
        serve_other_lot(&mut waiting, &mut kept, HOME, &mut scene);
        assert_eq!(scene.log[2..], ["close 6", "draw 5", "capture 5"]);
        assert!(answers.iter().all(|answer| answer.recv().unwrap().is_ok()));
    }

    #[test]
    fn a_lot_that_fails_to_draw_is_closed_and_named() {
        let (mut waiting, mut kept) = (Waiting::default(), Kept::default());
        let mut scene = Fake::default();
        let (home, answer) = (ask(&mut waiting, HOME), ask(&mut waiting, 5));
        serve_other_lot(&mut waiting, &mut kept, HOME, &mut scene);
        assert_eq!(scene.log, ["draw 5", "close 5"]);
        let error = format!("{:#}", answer.recv().unwrap().unwrap_err());
        assert_eq!(error, "cannot draw photo lot 0000000000000005: broken lot");
        assert!(home.try_recv().is_err(), "the window's photo still waits");
        assert!(kept.0.is_none());
    }

    #[test]
    fn an_absent_subject_ends_the_wait_with_its_own_status() {
        let (mut waiting, mut kept) = (Waiting::default(), Kept::default());
        let mut scene = Fake {
            models: Some(Models::Settled),
            ..Fake::default()
        };
        let answer = ask(&mut waiting, 5);
        for _ in 0..TRIES {
            assert!(answer.try_recv().is_err());
            serve_other_lot(&mut waiting, &mut kept, HOME, &mut scene);
        }
        let error = answer.recv().unwrap().unwrap_err();
        assert_eq!(error.downcast_ref::<WaitEnded>(), Some(&WaitEnded::Expired));
        assert!(format!("{error:#}").starts_with("nobody there"));
        assert!(!scene.log.contains(&"capture 5".to_owned()));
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
            assert_eq!(capture(0, 5, std::ptr::null(), 0, ptr, PHOTO_BYTES - 1), 0);
            assert_eq!(capture(0, 5, std::ptr::null(), 1, ptr, PHOTO_BYTES), 0);
            assert_eq!(
                capture(0, 5, std::ptr::null(), 0, std::ptr::null_mut(), PHOTO_BYTES),
                0
            );
        }
        assert!(bytes.iter().all(|&b| b == 0x33));
    }
}
