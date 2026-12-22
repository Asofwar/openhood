use std::{
    collections::BTreeMap,
    env,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
    thread,
};

use anyhow::{Context, Result};
use oh_dbpf::Tgi;
use oh_formats::{audio_snr, types::AUDIO_SNR};
use oh_vfs::{GameInstall, Vfs};

/// Count and lowest key per codec, storage kind and outcome.
type Outcomes = BTreeMap<(u8, u8, &'static str), (usize, Tgi)>;

/// Every resident EA Layer 3 SNR that wins in the VFS decodes. Prints only
/// counts and one key per codec, storage kind and outcome.
#[test]
#[ignore = "requires local Steam 1.67.2 game content"]
fn every_resident_ea_layer3_sample_decodes() -> Result<()> {
    let game = PathBuf::from(env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?);
    let user = env::var_os("OPENHOOD_USER_DIR").map(PathBuf::from);
    let install = GameInstall::discover_with_user_content(&game, user.as_deref())?;
    let scratch = tempfile::tempdir()?;
    let vfs = Vfs::with_cache(install.sources().to_vec(), &scratch.path().join("index"))?;
    let resources: Vec<_> = vfs.iter_type(AUDIO_SNR).collect();
    let next = AtomicUsize::new(0);
    let workers = thread::available_parallelism()?;
    let parts = thread::scope(|scope| {
        let work = || {
            let mut outcomes: Outcomes = BTreeMap::new();
            while let Some(resource) = resources.get(next.fetch_add(1, Ordering::Relaxed)) {
                let Ok(bytes) = vfs.read(resource) else {
                    continue;
                };
                if bytes.len() < 8 {
                    continue;
                }
                let outcome = match audio_snr::decode(&bytes) {
                    Ok(audio) if audio.samples.iter().all(|s| s.is_finite()) => "decoded",
                    Ok(_) => "non-finite",
                    Err(_) => "refused",
                };
                let (count, first) = outcomes
                    .entry((bytes[0], bytes[4] >> 6, outcome))
                    .or_insert((0, resource.tgi()));
                *count += 1;
                *first = (*first).min(resource.tgi());
            }
            outcomes
        };
        let threads: Vec<_> = (0..workers.get()).map(|_| scope.spawn(work)).collect();
        threads
            .into_iter()
            .map(|thread| thread.join().expect("decoder panicked"))
            .collect::<Vec<_>>()
    });
    let mut outcomes: Outcomes = BTreeMap::new();
    for (key, (count, first)) in parts.into_iter().flatten() {
        let total = outcomes.entry(key).or_insert((0, first));
        total.0 += count;
        total.1 = total.1.min(first);
    }
    for ((codec, storage, outcome), (count, first)) in &outcomes {
        println!("codec {codec:#04x} storage {storage}: {outcome} {count}, first {first}");
    }
    let count = |outcome| outcomes.get(&(0x05, 0, outcome)).map_or(0, |found| found.0);
    assert!(count("decoded") > 10_000);
    assert_eq!(count("refused"), 0);
    assert_eq!(count("non-finite"), 0);
    Ok(())
}
