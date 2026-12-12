use std::{collections::BTreeMap, env, path::PathBuf};

use anyhow::{Context, Result};
use oh_formats::{audio_snr, types::AUDIO_SNR};
use oh_vfs::{GameInstall, Vfs};

/// Every resident EA Layer 3 SNR that wins in the VFS decodes. Prints only
/// counts per codec, storage kind and outcome.
#[test]
#[ignore = "requires local Steam 1.67.2 game content"]
fn every_resident_ea_layer3_sample_decodes() -> Result<()> {
    let game = PathBuf::from(env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?);
    let user = env::var_os("OPENHOOD_USER_DIR").map(PathBuf::from);
    let install = GameInstall::discover_with_user_content(&game, user.as_deref())?;
    let scratch = tempfile::tempdir()?;
    let vfs = Vfs::with_cache(install.sources().to_vec(), &scratch.path().join("index"))?;
    let mut outcomes: BTreeMap<(u8, u8, &str), usize> = BTreeMap::new();
    for resource in vfs.iter_type(AUDIO_SNR) {
        let Ok(bytes) = vfs.read(&resource) else {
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
        *outcomes
            .entry((bytes[0], bytes[4] >> 6, outcome))
            .or_default() += 1;
    }
    for ((codec, storage, outcome), count) in &outcomes {
        println!("codec {codec:#04x} storage {storage}: {outcome} {count}");
    }
    assert!(outcomes.get(&(0x05, 0, "decoded")).copied().unwrap_or(0) > 10_000);
    assert_eq!(outcomes.get(&(0x05, 0, "refused")), None);
    assert_eq!(outcomes.get(&(0x05, 0, "non-finite")), None);
    Ok(())
}
