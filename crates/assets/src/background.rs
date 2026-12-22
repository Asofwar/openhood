use std::sync::atomic::{AtomicBool, Ordering};

/// Whether some loading thread of the process works at normal priority.
static TAKEN: AtomicBool = AtomicBool::new(false);

/// Does one piece of loading work, below normal priority if another thread is
/// inside such a piece at normal priority. An idle processor serves the low
/// ones at full speed, a full one hardly at all, so one of all has to stay.
///
/// Other systems than Windows keep the normal priority: they offer no lower
/// one that needs no further dependency.
pub fn share<R>(work: impl FnOnce() -> R) -> R {
    struct Turn(bool);
    impl Drop for Turn {
        fn drop(&mut self) {
            if self.0 {
                TAKEN.store(false, Ordering::Release);
            } else {
                set_low(false);
            }
        }
    }
    let turn = Turn(!TAKEN.swap(true, Ordering::Acquire));
    if !turn.0 {
        set_low(true);
    }
    work()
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
    use std::sync::{Arc, Barrier};
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, GetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_NORMAL,
    };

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
    fn one_loading_thread_of_all_lots_keeps_the_normal_priority() -> Result<()> {
        const NORMAL: i32 = THREAD_PRIORITY_NORMAL;
        const LOW: i32 = THREAD_PRIORITY_BELOW_NORMAL;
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
