//! Opens lots away from the thread that draws the frames, one at a time.
//!
//! The render thread owns the loader: it says which lots it wants, starts the
//! work and takes the results between messages. Nothing here knows the GPU.

use anyhow::Result;
use std::collections::BTreeMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{self, RecvTimeoutError, TryRecvError},
    Arc,
};
use std::thread;
use std::time::Duration;

/// The work of one load. It should fail soon after the flag is set.
pub(super) type Job<T> = Box<dyn FnOnce(&AtomicBool) -> Result<T> + Send>;

/// How long the end of a session waits for a load that was told to stop. A
/// load looks at the flag between textures, so it needs a fraction of this.
const STOP_WAIT: Duration = Duration::from_secs(2);

struct Running<K, T> {
    lot: u64,
    key: K,
    stop: Arc<AtomicBool>,
    done: mpsc::Receiver<Result<T>>,
}

/// Lots wanted open, each in the state `K`. The newest wish is loaded first
/// and stops the load of an older one, which starts over later unless it is
/// withdrawn. Asking again for the same lot in the same state changes nothing,
/// so two lots asked for on every frame do not take turns.
pub(super) struct Loader<K, T> {
    /// Oldest first, one for each lot.
    wishes: Vec<(u64, K)>,
    running: Option<Running<K, T>>,
    /// Loads that failed, until the next wish for that lot is told.
    failed: BTreeMap<u64, (K, anyhow::Error)>,
}

impl<K, T> Default for Loader<K, T> {
    fn default() -> Self {
        Self {
            wishes: Vec::new(),
            running: None,
            failed: BTreeMap::new(),
        }
    }
}

impl<K: Copy + PartialEq, T: Send + 'static> Loader<K, T> {
    /// Asks for a lot. Fails once with the reason when the same wish has
    /// failed; a later wish tries again.
    pub(super) fn want(&mut self, lot: u64, key: K) -> Result<()> {
        if let Some((failed, error)) = self.failed.remove(&lot) {
            if failed == key {
                return Err(error);
            }
        }
        if !self.wishes.contains(&(lot, key)) {
            self.wishes.retain(|&(wanted, _)| wanted != lot);
            self.wishes.push((lot, key));
        }
        Ok(())
    }

    /// Whether the load of this lot runs and is wanted.
    pub(super) fn loads(&self, lot: u64) -> bool {
        let running = self.running.as_ref().filter(|running| running.lot == lot);
        running.is_some_and(|running| self.wishes.last() == Some(&(lot, running.key)))
    }

    /// Whether a load runs or waits.
    pub(super) fn busy(&self) -> bool {
        self.running.is_some() || !self.wishes.is_empty()
    }

    /// Nobody needs the lot any more. A running load is told to stop.
    pub(super) fn withdraw(&mut self, lot: u64) {
        self.wishes.retain(|&(wanted, _)| wanted != lot);
        self.failed.remove(&lot);
        if let Some(running) = self.running.as_ref().filter(|running| running.lot == lot) {
            running.stop.store(true, Ordering::Relaxed);
        }
    }

    /// Takes a finished lot and starts the newest wish when no load runs.
    /// `begin` collects on this thread what the job needs. A panic in it
    /// fails the wish.
    pub(super) fn advance(
        &mut self,
        begin: impl FnOnce(u64, K) -> Result<Job<T>>,
    ) -> Option<(u64, K, T)> {
        let opened = self.reap();
        if self.running.is_none() {
            if let Some(&(lot, key)) = self.wishes.last() {
                let begun = catch_unwind(AssertUnwindSafe(|| begin(lot, key)))
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("reading the lot panicked")));
                match begun.and_then(|job| spawn(lot, key, job)) {
                    Ok(running) => self.running = Some(running),
                    Err(error) => self.fail(lot, key, error),
                }
            }
        }
        opened
    }

    fn reap(&mut self) -> Option<(u64, K, T)> {
        let running = self.running.as_ref()?;
        let (lot, key) = (running.lot, running.key);
        if self.wishes.last() != Some(&(lot, key)) {
            running.stop.store(true, Ordering::Relaxed);
        }
        let result = match running.done.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("the lot loader died")),
        };
        let stopped = running.stop.load(Ordering::Relaxed);
        self.running = None;
        if !self.wishes.contains(&(lot, key)) {
            discard(result);
            return None;
        }
        match result {
            Ok(opened) => {
                self.wishes.retain(|&(wanted, _)| wanted != lot);
                Some((lot, key, opened))
            }
            // It gave way to a newer wish and is loaded after that one.
            Err(_) if stopped => None,
            Err(error) => {
                self.fail(lot, key, error);
                None
            }
        }
    }

    fn fail(&mut self, lot: u64, key: K, error: anyhow::Error) {
        self.wishes.retain(|&(wanted, _)| wanted != lot);
        self.failed.insert(lot, (key, error));
    }
}

/// Drops a lot away from the frames: joining its decoders and freeing its
/// models took up to 70 ms. Without a thread the closure drops it here.
pub(super) fn discard<T: Send + 'static>(lot: T) {
    let _ = thread::Builder::new()
        .name("saved-lot-closer".to_owned())
        .spawn(move || drop(lot));
}

fn spawn<K, T: Send + 'static>(lot: u64, key: K, job: Job<T>) -> Result<Running<K, T>> {
    let stop = Arc::new(AtomicBool::new(false));
    let (sender, done) = mpsc::channel();
    let flag = Arc::clone(&stop);
    thread::Builder::new()
        .name("saved-lot-loader".to_owned())
        .spawn(move || {
            let result = catch_unwind(AssertUnwindSafe(|| job(&flag)))
                .unwrap_or_else(|_| Err(anyhow::anyhow!("the lot loader panicked")));
            // Without a receiver the lot is dropped here.
            let _ = sender.send(result);
        })?;
    Ok(Running {
        lot,
        key,
        stop,
        done,
    })
}

impl<K, T> Drop for Loader<K, T> {
    /// The GPU device should outlive the load, but a load that does not stop
    /// must not hold up the end of the session.
    fn drop(&mut self) {
        let Some(running) = self.running.take() else {
            return;
        };
        running.stop.store(true, Ordering::Relaxed);
        if let Err(RecvTimeoutError::Timeout) = running.done.recv_timeout(STOP_WAIT) {
            eprintln!(
                "The load of saved lot {:016X} did not stop in {STOP_WAIT:?}",
                running.lot
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::time::Instant;

    /// An open lot that counts how many of its kind exist.
    struct Lot(u64, Arc<AtomicUsize>);

    impl Lot {
        fn new(lot: u64, alive: &Arc<AtomicUsize>) -> Self {
            alive.fetch_add(1, Ordering::SeqCst);
            Self(lot, Arc::clone(alive))
        }
    }

    impl Drop for Lot {
        fn drop(&mut self) {
            self.1.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// Loads that finish only when told to, or stopped.
    #[derive(Default)]
    struct World {
        loader: Loader<u8, Lot>,
        started: Vec<(u64, u8)>,
        finish: BTreeMap<u64, mpsc::Sender<Result<()>>>,
        alive: Arc<AtomicUsize>,
        threads: Arc<AtomicUsize>,
    }

    impl World {
        fn advance(&mut self) -> Option<(u64, u8, Lot)> {
            let (started, finish) = (&mut self.started, &mut self.finish);
            let (alive, threads) = (&self.alive, &self.threads);
            self.loader.advance(|lot, key| {
                started.push((lot, key));
                let (sender, told) = mpsc::channel();
                finish.insert(lot, sender);
                let (alive, threads) = (Arc::clone(alive), Arc::clone(threads));
                Ok(Box::new(move |stop| {
                    assert_eq!(threads.fetch_add(1, Ordering::SeqCst), 0, "one at a time");
                    let result = loop {
                        if stop.load(Ordering::Relaxed) {
                            break Err(anyhow::anyhow!("stopped"));
                        }
                        match told.recv_timeout(Duration::from_millis(1)) {
                            Ok(result) => break result.map(|()| Lot::new(lot, &alive)),
                            Err(RecvTimeoutError::Timeout) => {}
                            Err(RecvTimeoutError::Disconnected) => panic!("broken lot"),
                        }
                    };
                    threads.fetch_sub(1, Ordering::SeqCst);
                    result
                }))
            })
        }

        /// Frames until one brings a lot or `enough` says so.
        fn frames(&mut self, enough: impl Fn(&Self) -> bool) -> Option<(u64, u8, Lot)> {
            let begin = Instant::now();
            while !enough(self) {
                if let Some(opened) = self.advance() {
                    return Some(opened);
                }
                assert!(begin.elapsed() < Duration::from_secs(20), "stuck");
                thread::sleep(Duration::from_millis(1));
            }
            None
        }

        fn finish(&self, lot: u64) {
            self.finish[&lot].send(Ok(())).unwrap();
        }
    }

    #[test]
    fn a_wish_is_loaded_once_and_handed_over() {
        let mut world = World::default();
        for _ in 0..3 {
            world.loader.want(5, 1).unwrap();
            assert!(world.advance().is_none());
        }
        world.finish(5);
        let (lot, key, opened) = world.frames(|_| false).unwrap();
        assert_eq!((lot, key, opened.0), (5, 1, 5));
        assert!(world.advance().is_none());
        assert_eq!(world.started, [(5, 1)]);
        drop(opened);
        assert_eq!(world.alive.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn the_newest_wish_goes_first_and_the_older_one_is_not_forgotten() {
        let mut world = World::default();
        world.loader.want(5, 1).unwrap();
        world.advance();
        // Both lots are asked for on every frame from here on.
        for _ in 0..3 {
            world.loader.want(6, 1).unwrap();
            world.loader.want(5, 1).unwrap();
            assert!(world.frames(|world| world.started.len() == 2).is_none());
        }
        assert_eq!(world.started, [(5, 1), (6, 1)]);
        world.finish(6);
        assert_eq!(world.frames(|_| false).unwrap().0, 6);
        assert!(world.frames(|world| world.started.len() == 3).is_none());
        world.finish(5);
        assert_eq!(world.frames(|_| false).unwrap().0, 5);
        assert_eq!(world.started, [(5, 1), (6, 1), (5, 1)]);
    }

    #[test]
    fn a_withdrawn_or_replaced_load_leaves_no_lot_behind() {
        let mut world = World::default();
        world.loader.want(5, 1).unwrap();
        world.advance();
        world.finish(5);
        // Finished, but evicted before the render thread took it.
        while world.alive.load(Ordering::SeqCst) == 0 {
            thread::yield_now();
        }
        world.loader.withdraw(5);
        assert!(world
            .frames(|world| world.alive.load(Ordering::SeqCst) == 0)
            .is_none());
        // The lot changed while it was loading.
        world.loader.want(5, 1).unwrap();
        world.advance();
        world.loader.want(5, 2).unwrap();
        assert!(world.frames(|world| world.started.len() == 3).is_none());
        world.finish(5);
        assert_eq!(world.frames(|_| false).unwrap().1, 2);
        assert_eq!(world.started, [(5, 1), (5, 1), (5, 2)]);
        assert_eq!(world.alive.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_failure_or_panic_is_told_once_and_can_be_tried_again() {
        let mut world = World::default();
        world.loader.want(5, 1).unwrap();
        world.advance();
        let told = world.finish.remove(&5).unwrap();
        told.send(Err(anyhow::anyhow!("no such lot"))).unwrap();
        assert!(world
            .frames(|world| world.loader.failed.contains_key(&5))
            .is_none());
        let error = world.loader.want(5, 1).unwrap_err();
        assert_eq!(error.to_string(), "no such lot");

        world.loader.want(5, 1).unwrap();
        world.advance();
        drop(world.finish.remove(&5));
        assert!(world
            .frames(|world| world.loader.failed.contains_key(&5))
            .is_none());
        world.threads.store(0, Ordering::SeqCst);
        let error = world.loader.want(5, 1).unwrap_err();
        assert_eq!(error.to_string(), "the lot loader panicked");

        world.loader.want(5, 1).unwrap();
        world.advance();
        world.finish(5);
        assert_eq!(world.frames(|_| false).unwrap().0, 5);
    }

    #[test]
    fn an_unwanted_lot_is_freed_away_from_the_frames() {
        struct Freed(mpsc::Sender<thread::ThreadId>);
        impl Drop for Freed {
            fn drop(&mut self) {
                let _ = self.0.send(thread::current().id());
            }
        }
        let (freed, by) = mpsc::channel();
        let mut loader = Loader::<u8, Freed>::default();
        loader.want(5, 1).unwrap();
        loader.advance(|_, _| Ok(Box::new(move |_: &AtomicBool| Ok(Freed(freed)))));
        loader.withdraw(5);
        let begin = Instant::now();
        while loader.running.is_some() {
            assert!(loader.advance(|_, _| unreachable!()).is_none());
            assert!(begin.elapsed() < Duration::from_secs(20), "stuck");
        }
        let by = by.recv_timeout(Duration::from_secs(20)).unwrap();
        assert_ne!(by, thread::current().id());
    }

    #[test]
    fn a_job_that_cannot_begin_fails_its_wish() {
        let mut loader = Loader::<u8, Lot>::default();
        loader.want(5, 1).unwrap();
        assert!(loader.advance(|_, _| anyhow::bail!("no edits")).is_none());
        assert_eq!(loader.want(5, 1).unwrap_err().to_string(), "no edits");
        loader.want(5, 1).unwrap();
        assert!(loader.advance(|_, _| panic!("broken edits")).is_none());
        let error = loader.want(5, 1).unwrap_err();
        assert_eq!(error.to_string(), "reading the lot panicked");
    }

    #[test]
    fn the_end_of_the_session_stops_the_load_and_waits_a_bounded_time() {
        let mut world = World::default();
        world.loader.want(5, 1).unwrap();
        world.advance();
        let (alive, threads) = (Arc::clone(&world.alive), Arc::clone(&world.threads));
        while threads.load(Ordering::SeqCst) == 0 {
            thread::yield_now();
        }
        let begin = Instant::now();
        drop(world.loader);
        assert!(begin.elapsed() < STOP_WAIT, "a load that stops is quick");
        assert_eq!(threads.load(Ordering::SeqCst), 0);

        // A load that ignores the flag drops its lot by itself.
        let mut loader = Loader::<u8, Lot>::default();
        let (release, held) = mpsc::channel::<()>();
        let job_alive = Arc::clone(&alive);
        loader.want(6, 1).unwrap();
        loader.advance(|lot, _| {
            Ok(Box::new(move |_: &AtomicBool| {
                let opened = Lot::new(lot, &job_alive);
                let _ = held.recv();
                Ok(opened)
            }))
        });
        let begin = Instant::now();
        drop(loader);
        assert!(begin.elapsed() < STOP_WAIT * 5);
        drop(release);
        while alive.load(Ordering::SeqCst) != 0 {
            assert!(begin.elapsed() < Duration::from_secs(20), "leaked a lot");
            thread::yield_now();
        }
    }
}
