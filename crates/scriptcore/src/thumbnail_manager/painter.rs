//! Paints portraits beside the simulation. The scripts have prepared the scene
//! and go on. The next step of the simulation takes the pictures over.
use super::portraits::Shot;
use std::{
    collections::VecDeque,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{Condvar, Mutex, MutexGuard, PoisonError},
    thread,
};

pub(crate) type Picture = Option<Vec<u8>>;
type Paint = Box<dyn FnOnce() -> Vec<Picture> + Send>;
type Finish = Box<dyn FnOnce(Vec<Picture>) + Send>;

/// Jobs that may wait before the scripts prepare no more scenes for lists.
const CROWD: usize = 2;

struct Job {
    /// The picture takes the place of one that the player already sees.
    urgent: bool,
    paint: Paint,
    finish: Finish,
}

struct State {
    waiting: VecDeque<Job>,
    painted: VecDeque<(Vec<Picture>, Finish)>,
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

    /// Urgent jobs go before the others, each kind in its order.
    fn push(&'static self, job: Job) {
        let mut state = self.lock();
        let place = if job.urgent {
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
            finish(pictures);
        }
    }

    fn finish_all(&self) {
        loop {
            self.deliver();
            let state = self
                .changed
                .wait_while(self.lock(), |state| {
                    state.delivering || (state.painting && state.painted.is_empty())
                })
                .unwrap_or_else(PoisonError::into_inner);
            if state.painted.is_empty() {
                return;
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
    PAINTER.push(Job {
        urgent,
        paint: Box::new(move || shots.iter().map(Shot::paint).collect()),
        finish: Box::new(finish),
    });
}

/// Paints one picture of a prepared outfit.
pub(crate) fn portrait(
    urgent: bool,
    shot: Option<Shot>,
    finish: impl FnOnce(Picture) + Send + 'static,
) {
    submit(urgent, shot.into_iter().collect(), move |pictures| {
        finish(pictures.into_iter().next().flatten())
    });
}

/// Whether the scenes of a list should wait: each holds the models of a Sim.
pub(super) fn is_crowded() -> bool {
    PAINTER.lock().waiting.len() >= CROWD
}

pub(crate) fn deliver() {
    PAINTER.deliver()
}

/// A save holds every picture whose scene was prepared before it began.
pub(crate) fn finish_all() {
    PAINTER.finish_all()
}

pub(super) fn reset() {
    PAINTER.reset()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::{mpsc, Arc},
        time::Duration,
    };

    type Log = Arc<Mutex<Vec<u8>>>;

    fn painter() -> &'static Painter {
        Box::leak(Box::new(Painter::new()))
    }

    /// A picture of one byte that is noted when it is handed over.
    fn job(id: u8, urgent: bool, log: &Log) -> Job {
        let log = Arc::clone(log);
        Job {
            urgent,
            paint: Box::new(move || vec![Some(vec![id])]),
            finish: Box::new(move |pictures| {
                let id = pictures.into_iter().next().flatten().map_or(0, |p| p[0]);
                log.lock().unwrap().push(id)
            }),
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
        painter.finish_all();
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
        painter.finish_all();
        assert_eq!(*log.lock().unwrap(), [1, 10, 11, 2, 3]);
    }

    #[test]
    fn a_save_waits_for_a_portrait_that_another_thread_hands_over() {
        let (painter, log) = (painter(), Log::default());
        let (begin, begun) = mpsc::channel();
        let noted = Arc::clone(&log);
        painter.push(Job {
            urgent: false,
            paint: Box::new(|| vec![Some(vec![1])]),
            finish: Box::new(move |_| {
                begin.send(()).unwrap();
                thread::sleep(Duration::from_millis(50));
                noted.lock().unwrap().push(1);
            }),
        });
        let step = thread::spawn(|| painter.finish_all());
        begun.recv().unwrap();
        painter.finish_all();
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
        painter.finish_all();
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
            job.finish = Box::new(move |mut pictures| {
                let png = pictures.pop().flatten().unwrap();
                scope::publish_asked_thumbnail(&world, key, asked.unwrap(), png);
            });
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
        painter.finish_all();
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
        painter.finish_all();
        assert_eq!(*log.lock().unwrap(), [0, 2]);
    }
}
