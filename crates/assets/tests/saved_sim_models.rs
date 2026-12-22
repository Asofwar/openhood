use std::{collections::BTreeSet, env, path::PathBuf, thread, time::Duration};

use anyhow::{ensure, Context, Result};
use oh_assets::{character_assembly, game_character, AssetServer};
use oh_dbpf::{Package, Tgi};
use oh_formats::{saved_outfits, sim_presets, types};
use oh_vfs::{GameInstall, Vfs};

/// Every outfit of the Sim service, worn or not.
fn saved_outfits(save: &Package) -> Result<Vec<(Tgi, Vec<u8>)>> {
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
    Ok(outfits)
}

/// Every Sim placed in the P01 save gets a drawable model from its saved outfit.
#[test]
#[ignore = "requires OPENHOOD_TEST_NHD, OPENHOOD_GAME_DIR and OPENHOOD_USER_DIR"]
fn placed_sims_build_from_sim_service_outfits() -> Result<()> {
    let save = Package::open(env::var_os("OPENHOOD_TEST_NHD").context("OPENHOOD_TEST_NHD")?)?;
    let outfits = saved_outfits(&save)?;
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

/// With the player's content every part of every saved outfit is found. Without
/// it the parts of the store are missing, and the game's defaults take over.
#[test]
#[ignore = "requires OPENHOOD_TEST_NHD, OPENHOOD_GAME_DIR and OPENHOOD_USER_DIR"]
fn every_saved_outfit_dresses_the_whole_body() -> Result<()> {
    let path = |name: &str| env::var_os(name).map(PathBuf::from).context("unset path");
    let save = Package::open(path("OPENHOOD_TEST_NHD")?)?;
    let outfits = saved_outfits(&save)?;
    let (game, user) = (path("OPENHOOD_GAME_DIR")?, path("OPENHOOD_USER_DIR")?);
    for (user, absent) in [(Some(user.as_path()), 0), (None, 212)] {
        let install = GameInstall::discover(&game)?;
        let install = match user {
            Some(user) => install.with_user_content(user)?,
            None => install,
        };
        let scratch = tempfile::tempdir()?;
        let vfs = Vfs::with_cache(install.sources().to_vec(), &scratch.path().join("index"))?;
        let mut server = AssetServer::new(vfs, 8, 512 * 1024 * 1024)?;
        character_assembly::register(&mut server)?;
        let (mut lost, mut undrawn, mut bare) = (0, BTreeSet::new(), Vec::new());
        let mut empty = 0;
        for (key, bytes) in &outfits {
            let saved = sim_presets::parse_simo(bytes)?;
            let vacant = |slot: &&sim_presets::OutfitPart| slot.key.is_none();
            empty += saved.parts.iter().filter(vacant).count();
            let named: Vec<_> = saved.parts.iter().map(|slot| slot.key).collect();
            let character = game_character::from_outfit(server.vfs(), *key, saved)?;
            let worn = character.outfit.parts.iter().map(|slot| slot.key);
            lost += named.iter().zip(worn).filter(|(a, b)| **a != *b).count();
            let request = character_assembly::request_installed(&server, &character.spec)?;
            let scene = loop {
                if let Some(scene) = request.scene() {
                    break scene;
                }
                thread::sleep(Duration::from_millis(1));
            };
            for issue in &scene.issues {
                undrawn.insert(format!("{issue:?}"));
            }
            let look = &character.outfit.appearance;
            // Toddlers and children also wear a diaper or nothing at all.
            if !matches!(look.species, Some(0x100 | 0x10000)) || look.age < 8 {
                continue;
            }
            let drawn = |body: u32| {
                let mut parts = scene.parts.iter().filter(|part| part.category.0 == body);
                parts.any(|part| part.meshes().next().is_some())
            };
            let covered = [1, 2, 3, 7].into_iter().all(drawn) && (drawn(4) || drawn(5) && drawn(6));
            if !covered {
                bare.push(*key);
            }
        }
        eprintln!(
            "{} outfits, {lost} parts replaced, {} without a part of the body: {bare:X?}",
            outfits.len(),
            bare.len()
        );
        eprintln!("{undrawn:#?}");
        ensure!(
            lost == absent,
            "{lost} parts are missing instead of {absent}"
        );
        ensure!(empty == 0, "{empty} slots name no part");
        ensure!(undrawn.is_empty(), "parts are not drawn");
        // One saved outfit holds nothing but clothes.
        ensure!(bare.len() <= 1, "Sims without a part of the body");
    }
    Ok(())
}
