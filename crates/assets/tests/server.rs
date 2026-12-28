use std::{
    sync::{mpsc, Arc, Barrier, Mutex},
    thread,
    time::{Duration, Instant},
};

use oh_assets::{AssetServer, AssetState, Handle, LoadedAsset};
use oh_dbpf::{PackageWriter, Tgi};
use oh_vfs::{Source, Vfs};

fn key(instance: u64) -> Tgi {
    Tgi {
        type_id: 1,
        group: 0,
        instance,
    }
}

fn fixture() -> anyhow::Result<(tempfile::TempDir, Vfs)> {
    let root = tempfile::tempdir()?;
    let package = root.path().join("fixture.package");
    let mut writer = PackageWriter::new();
    for index in 1..=4 {
        writer.add(key(index), &[index as u8; 4], false)?;
    }
    std::fs::write(&package, writer.finish()?)?;
    let vfs = Vfs::with_cache(
        vec![Source::new(&package, 0)],
        &root.path().join("fixture.idx"),
    )?;
    Ok((root, vfs))
}

fn read(vfs: &Vfs, key: Tgi) -> anyhow::Result<LoadedAsset<Vec<u8>>> {
    let entry = vfs
        .get(&key)
        .ok_or_else(|| anyhow::anyhow!("missing fixture key"))?;
    let data = vfs.read(&entry)?.into_owned();
    let bytes = data.len();
    Ok(LoadedAsset::new(data, bytes))
}

fn await_state<T: Send + Sync + 'static>(handle: &Handle<T>) -> AssetState<T> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match handle.state() {
            AssetState::Loading => {
                assert!(Instant::now() < deadline, "worker did not finish");
                thread::sleep(Duration::from_millis(2));
            }
            state => return state,
        }
    }
}

#[test]
fn concurrent_handles_share_one_vfs_decode() -> anyhow::Result<()> {
    let (_root, vfs) = fixture()?;
    let mut server = AssetServer::new(vfs, 2, 64)?;
    let (started, start) = mpsc::channel();
    let (resume, release) = mpsc::channel();
    let release = Mutex::new(release);
    server.register(move |vfs, key| {
        started.send(())?;
        release
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(5))?;
        read(vfs, key)
    })?;
    let barrier = Arc::new(Barrier::new(8));
    let handles = thread::scope(|scope| {
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let server = &server;
                let barrier = barrier.clone();
                scope.spawn(move || {
                    barrier.wait();
                    server.load::<Vec<u8>>(key(1))
                })
            })
            .collect();
        threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect::<Vec<_>>()
    });
    start.recv_timeout(Duration::from_secs(5))?;
    assert!(matches!(handles[0].state(), AssetState::Loading));
    resume.send(())?;
    for handle in &handles {
        let AssetState::Ready(data) = await_state(handle) else {
            panic!("fixture did not load")
        };
        assert_eq!(data.as_slice(), [1; 4]);
    }
    assert_eq!(server.metrics().loads, 1);
    assert_eq!(server.metrics().cache_hits, 7);
    assert_eq!(server.metrics().resident_bytes, 4);
    Ok(())
}

#[test]
fn budget_evicts_oldest_idle_asset_and_retains_borrowed_value() -> anyhow::Result<()> {
    let (_root, vfs) = fixture()?;
    let mut server = AssetServer::new(vfs, 1, 8)?;
    server.register(read)?;
    let first = server.load::<Vec<u8>>(key(1));
    let AssetState::Ready(pinned) = await_state(&first) else {
        panic!("fixture did not load")
    };
    drop(first);
    for index in [2, 3] {
        let handle = server.load::<Vec<u8>>(key(index));
        assert!(matches!(await_state(&handle), AssetState::Ready(_)));
    }
    assert_eq!(server.metrics().resident_bytes, 8);
    assert_eq!(pinned.as_slice(), [1; 4]);
    let recent = server.load::<Vec<u8>>(key(3));
    assert!(matches!(recent.state(), AssetState::Ready(_)));
    let evicted = server.load::<Vec<u8>>(key(2));
    assert!(matches!(await_state(&evicted), AssetState::Ready(_)));
    assert_eq!(server.metrics().loads, 4);
    assert_eq!(server.metrics().resident_bytes, 12);
    drop(pinned);
    assert_eq!(server.metrics().resident_bytes, 8);
    assert_eq!(server.metrics().evictions, 2);
    Ok(())
}

#[test]
fn resident_limit_admits_idle_eviction_but_denies_overcommit() -> anyhow::Result<()> {
    let (_root, vfs) = fixture()?;
    let mut server = AssetServer::with_resident_limit(vfs, 1, 4)?;
    server.register(read)?;
    let first = server.load::<Vec<u8>>(key(1));
    assert!(matches!(await_state(&first), AssetState::Ready(_)));
    let blocked = server.load::<Vec<u8>>(key(2));
    let AssetState::Failed(error) = await_state(&blocked) else {
        panic!("pinned asset must prevent overcommit");
    };
    assert!(error.contains("resident asset budget exceeded"));
    assert_eq!(server.metrics().resident_bytes, 4);
    drop(blocked);
    drop(first);
    let retry = server.load::<Vec<u8>>(key(2));
    assert!(matches!(await_state(&retry), AssetState::Ready(_)));
    assert_eq!(server.metrics().resident_bytes, 4);
    assert_eq!(server.metrics().evictions, 1);
    Ok(())
}

/// A request that only found no room is no broken resource: it comes as soon
/// as the assets in use leave enough, and is not decoded in vain before.
#[test]
fn a_refused_request_is_renewed_when_it_fits() -> anyhow::Result<()> {
    let (_root, vfs) = fixture()?;
    let mut server = AssetServer::with_resident_limit(vfs, 1, 4)?;
    server.register(read)?;
    let first = server.load::<Vec<u8>>(key(1));
    assert!(matches!(await_state(&first), AssetState::Ready(_)));
    let mut waiting = server.load::<Vec<u8>>(key(2));
    let mut other = waiting.clone();
    assert!(matches!(await_state(&waiting), AssetState::Failed(_)));
    assert!(waiting.is_refused());
    server.renew(&mut waiting);
    assert!(waiting.is_refused());
    assert_eq!(server.metrics().loads, 2, "there is still no room");
    drop(first);
    server.renew(&mut waiting);
    assert!(matches!(await_state(&waiting), AssetState::Ready(_)));
    // The value is there by now and fills the budget; it still serves both.
    server.renew(&mut other);
    assert!(matches!(await_state(&other), AssetState::Ready(_)));
    assert_eq!(server.metrics().loads, 3, "one load for both holders");
    Ok(())
}

/// What is larger than the whole budget never fits, so nobody waits for it.
#[test]
fn an_asset_above_the_whole_budget_is_not_refused_for_now_but_for_good() -> anyhow::Result<()> {
    let (_root, vfs) = fixture()?;
    let mut server = AssetServer::with_resident_limit(vfs, 1, 3)?;
    server.register(read)?;
    let mut large = server.load::<Vec<u8>>(key(1));
    assert!(matches!(await_state(&large), AssetState::Failed(_)));
    assert!(!large.is_refused());
    server.renew(&mut large);
    assert!(matches!(large.state(), AssetState::Failed(_)));
    assert_eq!(server.metrics().loads, 1);
    Ok(())
}

#[test]
fn nearest_queued_decode_runs_first_and_unused_request_is_cancelled() -> anyhow::Result<()> {
    let (_root, vfs) = fixture()?;
    let mut server = AssetServer::new(vfs, 1, 64)?;
    let (started, starts) = mpsc::channel();
    let (resume, release) = mpsc::channel();
    let release = Mutex::new(release);
    server.register(move |vfs, tgi| {
        started.send(tgi)?;
        if tgi == key(1) {
            release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))?;
        }
        read(vfs, tgi)
    })?;
    let _busy = server.load::<Vec<u8>>(key(1));
    let timeout = Duration::from_secs(5);
    assert_eq!(starts.recv_timeout(timeout)?, key(1));
    let far = server.load_at_distance::<Vec<u8>>(key(2), 90.0);
    let discarded = server.load_at_distance::<Vec<u8>>(key(3), 0.0);
    let near = server.load_at_distance::<Vec<u8>>(key(4), 150.0);
    let promoted = server.load_at_distance::<Vec<u8>>(key(4), 10.0);
    drop(discarded);
    resume.send(())?;
    assert_eq!(starts.recv_timeout(timeout)?, key(4));
    assert_eq!(starts.recv_timeout(timeout)?, key(2));
    assert!(matches!(await_state(&far), AssetState::Ready(_)));
    assert!(matches!(near.state(), AssetState::Ready(_)));
    assert!(matches!(promoted.state(), AssetState::Ready(_)));
    assert_eq!(server.metrics().loads, 3);
    Ok(())
}

#[test]
fn cache_hit_refreshes_eviction_order() -> anyhow::Result<()> {
    let (_root, vfs) = fixture()?;
    let mut server = AssetServer::new(vfs, 1, 8)?;
    server.register(read)?;
    for index in [1, 2, 1, 3] {
        let handle = server.load::<Vec<u8>>(key(index));
        assert!(matches!(await_state(&handle), AssetState::Ready(_)));
    }
    let refreshed = server.load::<Vec<u8>>(key(1));
    assert!(matches!(refreshed.state(), AssetState::Ready(_)));
    let expired = server.load::<Vec<u8>>(key(2));
    assert!(matches!(await_state(&expired), AssetState::Ready(_)));
    assert_eq!(server.metrics().loads, 4);
    assert_eq!(server.metrics().cache_hits, 2);
    Ok(())
}

#[test]
fn failed_decode_can_be_retried_after_releasing_its_handle() -> anyhow::Result<()> {
    let (_root, vfs) = fixture()?;
    let mut server = AssetServer::new(vfs, 1, 64)?;
    let attempts = std::sync::atomic::AtomicUsize::new(0);
    server.register(move |vfs, key| {
        anyhow::ensure!(
            attempts.fetch_add(1, std::sync::atomic::Ordering::Relaxed) > 0,
            "first request failed"
        );
        read(vfs, key)
    })?;
    let first = server.load::<Vec<u8>>(key(1));
    let AssetState::Failed(error) = await_state(&first) else {
        panic!("expected a failed load")
    };
    assert_eq!(error.as_ref(), "first request failed");
    assert_eq!(server.metrics().resident_bytes, 0);
    drop(first);
    let retry = server.load::<Vec<u8>>(key(1));
    let AssetState::Ready(bytes) = await_state(&retry) else {
        panic!("retry failed")
    };
    assert_eq!(bytes.as_slice(), [1; 4]);
    assert_eq!(server.metrics().loads, 2);
    Ok(())
}

#[test]
fn discarded_decode_cannot_publish_into_a_replacement_request() -> anyhow::Result<()> {
    let (_root, vfs) = fixture()?;
    let mut server = AssetServer::with_resident_limit(vfs, 1, 8)?;
    let (started, starts) = mpsc::channel();
    let (resume, release) = mpsc::channel();
    let release = Mutex::new(release);
    let attempts = std::sync::atomic::AtomicUsize::new(0);
    server.register(move |_vfs, _key| {
        let attempt = attempts.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        started.send(attempt)?;
        if attempt == 0 {
            release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))?;
        }
        Ok(LoadedAsset::new(vec![attempt as u8; 4], 4))
    })?;

    let deadline = Duration::from_secs(5);
    let stale = server.load::<Vec<u8>>(key(1));
    assert_eq!(starts.recv_timeout(deadline)?, 0);
    stale.discard();
    let fresh = server.load::<Vec<u8>>(key(1));
    resume.send(())?;
    assert_eq!(starts.recv_timeout(deadline)?, 1);
    let AssetState::Ready(data) = await_state(&fresh) else {
        panic!("replacement request failed");
    };
    assert_eq!(&*data, &[1; 4]);
    assert_eq!(server.metrics().resident_bytes, 4);
    drop(data);
    fresh.discard();
    assert_eq!(server.metrics().resident_bytes, 0);
    Ok(())
}
