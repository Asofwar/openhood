use std::{env, path::PathBuf};

use anyhow::{Context, Result};
use oh_formats::{audio_tuning, audio_xas, types::AUDIO_SNR};
use oh_vfs::{GameInstall, Vfs};

#[test]
#[ignore = "requires local Steam 1.67.2 game content and P01 profile"]
fn fridge_motor_matches_all_samples_from_the_installed_xas_decoder() -> Result<()> {
    let game = PathBuf::from(env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?);
    let user = PathBuf::from(env::var_os("OPENHOOD_USER_DIR").context("set OPENHOOD_USER_DIR")?);
    let install = GameInstall::discover_with_user_content(&game, Some(&user))?;
    let scratch = tempfile::tempdir()?;
    let vfs = Vfs::with_cache(install.sources().to_vec(), &scratch.path().join("index"))?;
    let event = audio_tuning::event_key("fridge_running_norm_lp");
    let descriptor = vfs.get(&event).context("fridge_running_norm_lp AUDT")?;
    let tuning = audio_tuning::parse(&vfs.read(&descriptor)?)?;
    let sources = tuning.samples.context("Samples property")?;
    assert_eq!(sources.len(), 1);
    let mut source = sources[0];
    assert_eq!(
        (source.type_id, source.group, source.instance),
        (u32::MAX, 0, 0xF2EB_9C07_B1A9_7E33)
    );
    source.type_id = AUDIO_SNR;
    source.group = event.group;
    let entry = vfs.get(&source).context("fridge_running_norm_lp sample")?;
    let decoded = audio_xas::decode(&vfs.read(&entry)?)?;
    assert_eq!(
        (
            decoded.sample_rate,
            decoded.samples.len(),
            decoded.loop_start
        ),
        (32000, 57567, Some(0))
    );
    // FNV-1a of the little-endian f32 output of the original 1.67.2 SSE decoder.
    let actual = decoded
        .samples
        .iter()
        .flat_map(|s| s.to_le_bytes())
        .fold(0xcbf29ce484222325u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
        });
    assert_eq!(actual, 0x73db2d0b528f378c);
    Ok(())
}
