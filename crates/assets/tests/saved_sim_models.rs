use std::{collections::BTreeSet, env, path::PathBuf, thread, time::Duration};

use anyhow::{Context, Result};
use oh_assets::{character_assembly, game_character, AssetServer};
use oh_dbpf::{Package, Tgi};
use oh_formats::{saved_outfits, sim_presets, types};
use oh_vfs::{GameInstall, Vfs};

/// Every Sim placed in the P01 save gets a drawable model from its saved outfit.
#[test]
#[ignore = "requires OPENHOOD_TEST_NHD, OPENHOOD_GAME_DIR and OPENHOOD_USER_DIR"]
fn placed_sims_build_from_sim_service_outfits() -> Result<()> {
    let save = Package::open(env::var_os("OPENHOOD_TEST_NHD").context("OPENHOOD_TEST_NHD")?)?;
    let read = |key: Tgi| -> Result<Option<Vec<u8>>> {
        save.entries()
            .iter()
            .find(|entry| entry.tgi == key)
            .map(|entry| Ok(save.read(entry)?.into_owned()))
            .transpose()
    };
    let ids = saved_outfits::parse_key_ids(&read(saved_outfits::KEY_TABLE)?.context("key table")?)?;
    let mut outfits = Vec::new();
    for instance in saved_outfits::FIRST_OUTFIT_CHUNK.. {
        let key = Tgi {
            type_id: saved_outfits::STREAM_TYPE,
            group: 0,
            instance,
        };
        let Some(chunk) = read(key)? else { break };
        outfits.extend(saved_outfits::parse_outfit_chunk(&chunk, &ids)?);
    }
    // Placed Sims reference their current outfit from the per-lot key tables.
    let mut placed = BTreeSet::new();
    for entry in save.entries() {
        if entry.tgi.type_id == 0x05ED_1226 && entry.tgi.group == 0x00F0_B54D {
            let table = saved_outfits::parse_key_ids(&save.read(entry)?)?;
            placed.extend(table.keys().filter(|key| key.type_id == types::SIMO));
        }
    }
    assert_eq!(placed.len(), 54);

    let game = PathBuf::from(env::var_os("OPENHOOD_GAME_DIR").context("OPENHOOD_GAME_DIR")?);
    let user = PathBuf::from(env::var_os("OPENHOOD_USER_DIR").context("OPENHOOD_USER_DIR")?);
    let install = GameInstall::discover_with_user_content(&game, Some(&user))?;
    let scratch = tempfile::tempdir()?;
    let vfs = Vfs::with_cache(install.sources().to_vec(), &scratch.path().join("index"))?;
    let mut server = AssetServer::new(vfs, 3, 256 * 1024 * 1024)?;
    character_assembly::register(&mut server)?;

    let mut failures = Vec::new();
    for key in &placed {
        let (_, bytes) = outfits
            .iter()
            .find(|(outfit, _)| outfit == key)
            .with_context(|| format!("outfit {key} is not in the Sim service stream"))?;
        let character =
            game_character::from_outfit(server.vfs(), *key, sim_presets::parse_simo(bytes)?)?;
        let rig = character.rig_key();
        let request = character_assembly::request_installed(&server, &character.spec)?;
        let scene = loop {
            if let Some(scene) = request.scene() {
                break scene;
            }
            thread::sleep(Duration::from_millis(1));
        };
        let appearance = &character.outfit.appearance;
        if scene.bounds.is_none() || rig.is_none_or(|rig| server.vfs().get(&rig).is_none()) {
            failures.push((*key, appearance.species, appearance.age, rig));
        }
    }
    assert!(
        failures.is_empty(),
        "no drawable model or rig: {failures:?}"
    );
    Ok(())
}
