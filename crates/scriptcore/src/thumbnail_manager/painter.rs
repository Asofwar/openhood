//! Paints portraits beside the simulation. The scripts have prepared the scene
//! and go on. The next step of the simulation takes the pictures over.
use super::portraits::Shot;
use oh_dbpf::Tgi;
use std::{
    collections::VecDeque,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{Condvar, Mutex, MutexGuard, PoisonError},
    thread,
    time::{Duration, Instant},
};

pub(crate) type Picture = Option<Vec<u8>>;
type Paint = Box<dyn FnOnce() -> Vec<Picture> + Send>;
type Finish = Box<dyn FnOnce(Vec<Picture>) + Send>;

/// Jobs that may wait before the scripts prepare no more scenes for lists.
const CROWD: usize = 2;

/// How long a save waits. A lost GPU device can take minutes to come back.
const SAVE_WAIT: Duration = Duration::from_secs(5);

/// Requests that differ only in the look of the outfit. The key of an image
/// leaves out some poses and whether the picture is stored.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Subject {
    pub key: Tgi,
    pub index: i32,
    pub cache: bool,
}

struct Job {
    /// A newer job of the same subject takes the place of one that waits.
    subject: Option<Subject>,
    /// The picture takes the place of one that the player already sees.
    urgent: bool,
    paint: Paint,
    /// Also those of the jobs that this one replaced, the oldest first.
    finish: Vec<Finish>,
}

struct State {
    waiting: VecDeque<Job>,
    painted: VecDeque<(Vec<Picture>, Vec<Finish>)>,
    /// A thread paints until nothing waits.
    painting: bool,
    delivering: bool,
    session: u64,
}

struct Painter {
    state: Mutex<State>,
    changed: Condvar,
}

static PAINTER: Painter = Painter::new();

impl Painter {
    const fn new() -> Self {
        Self {
            state: Mutex::new(State {
                waiting: VecDeque::new(),
                painted: VecDeque::new(),
                painting: false,
                delivering: false,
                session: 0,
            }),
            changed: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Urgent jobs go before the others, each kind in its order. A job that
    /// replaces another keeps its place, unless it is more urgent.
    fn push(&'static self, mut job: Job) {
        let mut state = self.lock();
        let same = |old: &Job| old.subject.is_some() && old.subject == job.subject;
        let replaced = state.waiting.iter().position(same);
        let old = replaced.and_then(|place| Some((place, state.waiting.remove(place)?)));
        let mut kept = None;
        if let Some((place, mut old)) = old {
            kept = (old.urgent || !job.urgent).then_some(place);
            job.urgent |= old.urgent;
            old.finish.append(&mut job.finish);
            job.finish = old.finish;
        }
        let place = if let Some(place) = kept {
            place
        } else if job.urgent {
            state
                .waiting
                .iter()
                .take_while(|other| other.urgent)
                .count()
        } else {
            state.waiting.len()
        };
        state.waiting.insert(place, job);
        if std::mem::replace(&mut state.painting, true) {
            return;
        }
        drop(state);
        let started = thread::Builder::new()
            .name("portrait-painter".to_owned())
            .spawn(move || self.run());
        if started.is_err() {
            self.run()
        }
    }

    fn run(&self) {
        loop {
            let mut state = self.lock();
            let Some(job) = state.waiting.pop_front() else {
                state.painting = false;
                self.changed.notify_all();
                return;
            };
            let session = state.session;
            drop(state);
            let pictures = catch_unwind(AssertUnwindSafe(job.paint)).unwrap_or_default();
            let mut state = self.lock();
            if session == state.session {
                state.painted.push_back((pictures, job.finish));
                self.changed.notify_all();
            }
        }
    }

    /// Hands over what is painted, in order and outside the lock.
    fn deliver(&self) {
        struct Delivery<'a>(&'a Painter);
        impl Drop for Delivery<'_> {
            fn drop(&mut self) {
                self.0.lock().delivering = false;
                self.0.changed.notify_all();
            }
        }
        loop {
            let mut state = self.lock();
            if state.delivering {
                return;
            }
            let Some((pictures, finish)) = state.painted.pop_front() else {
                return;
            };
            state.delivering = true;
            drop(state);
            let _delivery = Delivery(self);
            for finish in finish {
                finish(pictures.clone());
            }
        }
    }

    /// Returns how many jobs are not handed over when the time is up.
    fn finish_all(&self, limit: Duration) -> usize {
        let end = Instant::now() + limit;
        loop {
            self.deliver();
            let left = end.saturating_duration_since(Instant::now());
            let (state, wait) = self
                .changed
                .wait_timeout_while(self.lock(), left, |state| {
                    state.delivering || (state.painting && state.painted.is_empty())
                })
                .unwrap_or_else(PoisonError::into_inner);
            if wait.timed_out() {
                return state.waiting.len()
                    + state.painted.len()
                    + usize::from(state.painting)
                    + usize::from(state.delivering);
            }
            if state.painted.is_empty() {
                return 0;
            }
        }
    }

    fn reset(&self) {
        let old = {
            let mut state = self.lock();
            state.session = state.session.wrapping_add(1);
            (
                std::mem::take(&mut state.waiting),
                std::mem::take(&mut state.painted),
            )
        };
        drop(old);
    }
}

/// `finish` gets one entry for each shot, or none at all after a panic.
pub(super) fn submit(
    urgent: bool,
    shots: Vec<Shot>,
    finish: impl FnOnce(Vec<Picture>) + Send + 'static,
) {
    push(None, urgent, shots, finish)
}

fn push(
    subject: Option<Subject>,
    urgent: bool,
    shots: Vec<Shot>,
    finish: impl FnOnce(Vec<Picture>) + Send + 'static,
) {
    PAINTER.push(Job {
        subject,
        urgent,
        paint: Box::new(move || shots.iter().map(Shot::paint).collect()),
        finish: vec![Box::new(finish)],
    });
}

/// Paints one picture of a prepared outfit. A newer look of the subject also
/// goes to those who asked for one that still waits.
pub(crate) fn portrait(
    subject: Subject,
    urgent: bool,
    shot: Option<Shot>,
    finish: impl FnOnce(Picture) + Send + 'static,
) {
    // Without a scene there is no newer look.
    let subject = shot.is_some().then_some(subject);
    push(
        subject,
        urgent,
        shot.into_iter().collect(),
        move |pictures| finish(pictures.into_iter().next().flatten()),
    );
}

/// Whether the scenes of a list should wait: each holds the models of a Sim.
pub(super) fn is_crowded() -> bool {
    PAINTER.lock().waiting.len() >= CROWD
}

pub(crate) fn deliver() {
    PAINTER.deliver()
}

/// A save holds every picture whose scene was prepared before it began. After
/// the limit it goes on with the previous ones, the new ones come later.
pub(crate) fn finish_all() {
    let left = PAINTER.finish_all(SAVE_WAIT);
    if left != 0 {
        eprintln!("The save keeps the previous pictures of {left} portraits, they are not painted after {SAVE_WAIT:?}");
    }
}

pub(super) fn reset() {
    PAINTER.reset()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{mpsc, Arc};

    type Log = Arc<Mutex<Vec<u8>>>;

    fn painter() -> &'static Painter {
        Box::leak(Box::new(Painter::new()))
    }

    /// A picture of one byte that is noted when it is handed over.
    fn job(id: u8, urgent: bool, log: &Log) -> Job {
        let log = Arc::clone(log);
        Job {
            subject: None,
            urgent,
            paint: Box::new(move || vec![Some(vec![id])]),
            finish: vec![Box::new(move |pictures| {
                let id = pictures.into_iter().next().flatten().map_or(0, |p| p[0]);
                log.lock().unwrap().push(id)
            })],
        }
    }

    /// A job that has begun and paints until the sender is used or dropped.
    fn slow(painter: &'static Painter, id: u8, log: &Log) -> mpsc::Sender<()> {
        let (begin, begun) = mpsc::channel();
        let (go, gone) = mpsc::channel::<()>();
        let mut job = job(id, false, log);
        job.paint = Box::new(move || {
            let _ = begin.send(());
            let _ = gone.recv();
            vec![Some(vec![id])]
        });
        painter.push(job);
        begun.recv().unwrap();
        go
    }

    #[test]
    fn a_step_goes_on_while_a_portrait_is_painted() {
        let (painter, log) = (painter(), Log::default());
        let go = slow(painter, 1, &log);
        painter.deliver();
        assert!(log.lock().unwrap().is_empty());
        go.send(()).unwrap();
        painter.finish_all(SAVE_WAIT);
        assert_eq!(*log.lock().unwrap(), [1]);
    }

    #[test]
    fn portraits_come_in_the_order_of_their_requests_and_urgent_ones_first() {
        let (painter, log) = (painter(), Log::default());
        let go = slow(painter, 1, &log);
        for (id, urgent) in [(2, false), (10, true), (3, false), (11, true)] {
            painter.push(job(id, urgent, &log));
        }
        drop(go);
        painter.finish_all(SAVE_WAIT);
        assert_eq!(*log.lock().unwrap(), [1, 10, 11, 2, 3]);
    }

    #[test]
    fn a_newer_look_takes_the_place_of_one_that_waits() {
        let (painter, log) = (painter(), Log::default());
        let look = |id: u8, urgent: bool, index: i32| {
            let key = Tgi {
                type_id: 0x0580_a2ce,
                group: 0,
                instance: 0xCA5,
            };
            let cache = true;
            let mut job = job(id, urgent, &log);
            job.subject = Some(Subject { key, index, cache });
            job
        };
        let go = slow(painter, 1, &log);
        painter.push(look(10, true, 0));
        painter.push(look(20, true, 1));
        painter.push(look(30, false, 2));
        for id in 11..=13 {
            painter.push(look(id, true, 0));
        }
        painter.push(look(31, true, 2));
        assert_eq!(painter.lock().waiting.len(), 3);
        drop(go);
        assert_eq!(painter.finish_all(SAVE_WAIT), 0);
        // Whoever asked for an older look gets the newest too.
        let shown = [1, 13, 13, 13, 13, 20, 31, 31];
        assert_eq!(*log.lock().unwrap(), shown);
    }

    #[test]
    fn a_save_goes_on_without_a_portrait_that_does_not_come() {
        let (painter, log) = (painter(), Log::default());
        let go = slow(painter, 1, &log);
        painter.push(job(2, false, &log));
        assert_eq!(painter.finish_all(Duration::from_millis(20)), 2);
        assert!(log.lock().unwrap().is_empty());
        drop(go);
        // They still come, for the next save.
        assert_eq!(painter.finish_all(SAVE_WAIT), 0);
        assert_eq!(*log.lock().unwrap(), [1, 2]);
    }

    #[test]
    fn a_save_waits_for_a_portrait_that_another_thread_hands_over() {
        let (painter, log) = (painter(), Log::default());
        let (begin, begun) = mpsc::channel();
        let noted = Arc::clone(&log);
        painter.push(Job {
            subject: None,
            urgent: false,
            paint: Box::new(|| vec![Some(vec![1])]),
            finish: vec![Box::new(move |_| {
                begin.send(()).unwrap();
                thread::sleep(Duration::from_millis(50));
                noted.lock().unwrap().push(1);
            })],
        });
        let step = thread::spawn(|| painter.finish_all(SAVE_WAIT));
        begun.recv().unwrap();
        painter.finish_all(SAVE_WAIT);
        assert_eq!(*log.lock().unwrap(), [1]);
        step.join().unwrap();
    }

    #[test]
    fn a_session_that_ends_takes_its_portraits_along() {
        let (painter, log) = (painter(), Log::default());
        let go = slow(painter, 1, &log);
        painter.push(job(2, false, &log));
        painter.reset();
        painter.push(job(3, false, &log));
        drop(go);
        painter.finish_all(SAVE_WAIT);
        assert_eq!(*log.lock().unwrap(), [3]);
    }

    #[test]
    fn a_save_holds_the_last_look_that_was_still_being_painted() {
        use crate::save_resource_scope as scope;
        use oh_dbpf::{Package, PackageWriter, Tgi};
        let _serial = crate::saved_native_reader::TEST_WORLD
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let empty = PackageWriter::new().finish().unwrap();
        let world = Arc::new(Package::from_bytes(empty).unwrap());
        let _mount = scope::mount_saved_world(Arc::clone(&world), None, None).unwrap();
        let key = Tgi {
            type_id: 0x0580_a2ce,
            group: 0,
            instance: 0xCA5,
        };
        let painter = painter();
        let look = |id: u8| {
            let (world, asked) = (Arc::clone(&world), scope::ask_thumbnail(&world, key));
            let mut job = job(id, false, &Log::default());
            job.finish = vec![Box::new(move |mut pictures| {
                let png = pictures.pop().flatten().unwrap();
                scope::publish_asked_thumbnail(&world, key, asked.unwrap(), png);
            })];
            job
        };
        let go = slow(painter, 9, &Log::default());
        painter.push(look(1));
        painter.push(look(2));
        let saved = || scope::changes(&world).unwrap().resources.remove(&key);
        assert_eq!(saved(), None);
        let paint = thread::spawn(move || {
            thread::sleep(Duration::from_millis(20));
            drop(go)
        });
        painter.finish_all(SAVE_WAIT);
        assert_eq!(saved(), Some(vec![2]));
        paint.join().unwrap();
    }

    #[test]
    fn a_failed_portrait_does_not_stop_the_next() {
        let (painter, log) = (painter(), Log::default());
        let mut bad = job(1, false, &log);
        bad.paint = Box::new(|| panic!("no picture"));
        painter.push(bad);
        painter.push(job(2, false, &log));
        painter.finish_all(SAVE_WAIT);
        assert_eq!(*log.lock().unwrap(), [0, 2]);
    }
}
