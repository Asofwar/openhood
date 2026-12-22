use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

/// Whether a loading thread works at normal priority for the lot on screen.
static WATCHED: AtomicBool = AtomicBool::new(false);
/// The same for all other lots, which leave it free while that one loads.
static OTHERS: AtomicBool = AtomicBool::new(false);

/// Does one piece of loading work, below normal priority if another thread is
/// inside such a piece at normal priority. An idle processor serves the low
/// ones at full speed, a full one hardly at all, so one of all has to stay.
/// It belongs to the lot on screen, the `watched` one, whenever that loads:
/// a neighbour then only finishes the piece it has begun.
///
/// Other systems than Windows keep the normal priority: they offer no lower
/// one that needs no further dependency.
pub fn share<R>(watched: bool, work: impl FnOnce() -> R) -> R {
    struct Turn(Option<&'static AtomicBool>);
    impl Drop for Turn {
        fn drop(&mut self) {
            match self.0 {
                Some(place) => place.store(false, Ordering::Release),
                None => set_low(false),
            }
        }
    }
    let place = if watched { &WATCHED } else { &OTHERS };
    let given =
        (watched || !WATCHED.load(Ordering::Relaxed)) && !place.swap(true, Ordering::Acquire);
    let turn = Turn(given.then_some(place));
    if turn.0.is_none() {
        set_low(true);
    }
    work()
}

/// Gives a thread inside such a piece the normal priority.
pub fn raise<T>(thread: &JoinHandle<T>) {
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::Threading::{SetThreadPriority, THREAD_PRIORITY_NORMAL};
        // SAFETY: the handle stays open as long as its owner. A refusal leaves
        // the old priority.
        unsafe { SetThreadPriority(thread.as_raw_handle(), THREAD_PRIORITY_NORMAL) };
    }
    #[cfg(not(windows))]
    let _ = thread;
}

fn set_low(low: bool) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
            THREAD_PRIORITY_NORMAL,
        };
        let priority = if low {
            THREAD_PRIORITY_BELOW_NORMAL
        } else {
            THREAD_PRIORITY_NORMAL
        };
        // SAFETY: the pseudo handle of the calling thread is always valid. A
        // refusal leaves the old priority, which is only less considerate.
        unsafe { SetThreadPriority(GetCurrentThread(), priority) };
    }
    #[cfg(not(windows))]
    let _ = low;
}

#[cfg(all(test, windows))]
mod tests {
    use crate::{AssetServer, AssetState, LoadedAsset};
    use anyhow::Result;
    use oh_dbpf::Tgi;
    use oh_vfs::Vfs;
    use std::sync::{Arc, Barrier, Mutex};
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, GetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_NORMAL,
    };

    /// The places at normal priority belong to the process.
    static ALONE: Mutex<()> = Mutex::new(());

    fn priority() -> i32 {
        // SAFETY: the pseudo handle of the calling thread is always valid.
        unsafe { GetThreadPriority(GetCurrentThread()) }
    }

    /// The priorities of two workers of every server, all busy at once.
    fn priorities<const N: usize>(servers: [AssetServer; N]) -> Result<Vec<i32>> {
        let all = Arc::new(Barrier::new(2 * N));
        let mut found = Vec::new();
        let servers = servers.map(|mut server| {
            let all = all.clone();
            let registered = server.register(move |_, _| {
                all.wait();
                let found = priority();
                all.wait();
                Ok(LoadedAsset::new(found, 4))
            });
            let handles = [1, 2].map(|instance| {
                server.load::<i32>(Tgi {
                    type_id: 1,
                    group: 0,
                    instance,
                })
            });
            (registered, handles, server)
        });
        for (registered, handles, _server) in servers {
            registered?;
            for handle in handles {
                found.push(loop {
                    match handle.state() {
                        AssetState::Ready(value) => break *value,
                        AssetState::Failed(error) => anyhow::bail!("{error}"),
                        _ => std::thread::yield_now(),
                    }
                });
            }
        }
        found.sort_unstable();
        Ok(found)
    }

    #[test]
    fn the_lot_on_screen_comes_before_its_neighbours() {
        use crate::background::share;
        const NORMAL: i32 = THREAD_PRIORITY_NORMAL;
        const LOW: i32 = THREAD_PRIORITY_BELOW_NORMAL;
        let _alone = ALONE.lock().unwrap();
        let neighbour = || {
            std::thread::spawn(|| share(false, priority))
                .join()
                .unwrap()
        };
        // It does not wait for a neighbour to finish its picture.
        share(false, || {
            let watched = std::thread::spawn(|| share(true, priority));
            assert_eq!(watched.join().unwrap(), NORMAL);
        });
        share(true, || assert_eq!(neighbour(), LOW));
        assert_eq!(neighbour(), NORMAL);
    }

    #[test]
    fn a_neighbour_that_comes_on_screen_gets_the_normal_priority() {
        use crate::background::{raise, share};
        let _alone = ALONE.lock().unwrap();
        let both = Arc::new(Barrier::new(2));
        let inside = both.clone();
        share(true, || {
            let thread = std::thread::spawn(move || {
                share(false, || {
                    let before = priority();
                    inside.wait();
                    inside.wait();
                    [before, priority()]
                })
            });
            both.wait();
            raise(&thread);
            both.wait();
            assert_eq!(
                thread.join().unwrap(),
                [THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_NORMAL]
            );
        });
    }

    #[test]
    fn one_loading_thread_of_all_lots_keeps_the_normal_priority() -> Result<()> {
        const NORMAL: i32 = THREAD_PRIORITY_NORMAL;
        const LOW: i32 = THREAD_PRIORITY_BELOW_NORMAL;
        let _alone = ALONE.lock().unwrap();
        let lot = || AssetServer::with_resident_limit(Vfs::new(Vec::new())?, 2, 1024);
        // The second round finds the place free again.
        for _ in 0..2 {
            assert_eq!(priorities([lot()?, lot()?])?, [LOW, LOW, LOW, NORMAL]);
        }
        let other = AssetServer::new(Vfs::new(Vec::new())?, 2, 1024)?;
        assert_eq!(priorities([other])?, [NORMAL; 2]);
        assert_eq!(priority(), NORMAL);
        Ok(())
    }
}
