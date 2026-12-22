/// Lets the calling thread run only on processor time that threads of normal
/// priority leave over. An idle processor serves it at full speed, a full one
/// hardly at all: leave one thread of a pool as it is, so that its work ends.
///
/// Other systems keep the normal priority: they offer no lower one that needs
/// no further dependency.
pub fn yield_to_foreground() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
        };
        // SAFETY: the pseudo handle of the calling thread is always valid. A
        // refusal leaves the normal priority, which is only less considerate.
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
    }
}

#[cfg(all(test, windows))]
mod tests {
    use crate::{AssetServer, AssetState, LoadedAsset};
    use anyhow::Result;
    use oh_dbpf::Tgi;
    use oh_vfs::Vfs;
    use std::sync::Barrier;
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, GetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_NORMAL,
    };

    fn priority() -> i32 {
        // SAFETY: the pseudo handle of the calling thread is always valid.
        unsafe { GetThreadPriority(GetCurrentThread()) }
    }

    /// The priorities of the two workers of a server, the lower first.
    fn worker_priorities(mut server: AssetServer) -> Result<[i32; 2]> {
        let both = Barrier::new(2);
        server.register(move |_, _| {
            both.wait();
            Ok(LoadedAsset::new(priority(), 4))
        })?;
        let handles = [1, 2].map(|instance| {
            server.load::<i32>(Tgi {
                type_id: 1,
                group: 0,
                instance,
            })
        });
        let mut found = [0; 2];
        for (found, handle) in found.iter_mut().zip(&handles) {
            *found = loop {
                match handle.state() {
                    AssetState::Ready(value) => break *value,
                    AssetState::Failed(error) => anyhow::bail!("{error}"),
                    _ => std::thread::yield_now(),
                }
            };
        }
        found.sort_unstable();
        Ok(found)
    }

    #[test]
    fn all_decoders_of_the_scenery_but_one_yield_to_the_game() -> Result<()> {
        const NORMAL: i32 = THREAD_PRIORITY_NORMAL;
        let scenery = AssetServer::with_resident_limit(Vfs::new(Vec::new())?, 2, 1024)?;
        assert_eq!(
            worker_priorities(scenery)?,
            [THREAD_PRIORITY_BELOW_NORMAL, NORMAL]
        );
        let other = AssetServer::new(Vfs::new(Vec::new())?, 2, 1024)?;
        assert_eq!(worker_priorities(other)?, [NORMAL; 2]);
        assert_eq!(priority(), NORMAL);
        Ok(())
    }
}
