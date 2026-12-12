use std::{env, path::PathBuf};

use anyhow::{ensure, Context, Result};
use oh_dbpf::DbpfError;
use oh_formats::audio_tuning::{event_key, has_modifier};
use oh_vfs::{GameInstall, Vfs};

#[test]
#[ignore = "requires the local Steam 1.67.2 installation and the P01 user profile"]
fn winning_audio_sources_leave_the_pool_event_without_a_stream() -> Result<()> {
    let game = PathBuf::from(env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?);
    let user = PathBuf::from(env::var_os("OPENHOOD_USER_DIR").context("set OPENHOOD_USER_DIR")?);
    let install = GameInstall::discover_with_user_content(&game, Some(&user))?;
    let scratch = tempfile::tempdir()?;
    let vfs = Vfs::with_cache(install.sources().to_vec(), &scratch.path().join("index"))?;
    let name = "pool_water_loop";
    let event_key = event_key(name);
    let mut event_groups = vfs
        .iter_type(event_key.type_id)
        .filter(|entry| entry.tgi().instance == event_key.instance);
    let event = event_groups.next().context("missing pool event from VFS")?;
    ensure!(
        event.tgi() == event_key && event_groups.next().is_none(),
        "alternate pool audio group"
    );
    let error = vfs
        .read(&event)
        .expect_err("the winning event has no stream");
    assert!(matches!(
        error.downcast_ref::<DbpfError>(),
        Some(DbpfError::NoResourceStream(key)) if *key == event_key
    ));
    let modifiers = vfs
        .get(&oh_formats::audio_tuning::event_key("modifiers"))
        .context("missing modifiers in VFS")?;
    assert!(!has_modifier(&vfs.read(&modifiers)?, name)?);
    Ok(())
}
