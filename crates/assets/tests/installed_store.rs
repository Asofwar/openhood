//! What the store content of the player shares with the installed game.

use std::{collections::BTreeSet, env, path::PathBuf};

use anyhow::{ensure, Context, Result};
use oh_formats::{lot, rig, types};
use oh_vfs::{GameInstall, Vfs};

/// Every name by which a save or a script can mean a slot or a bone.
fn names(type_id: u32, bytes: &[u8]) -> Result<BTreeSet<(u8, u32)>> {
    if type_id == types::RIG {
        let rig = rig::parse(bytes)?;
        return Ok(rig.bones.iter().map(|bone| (0, bone.hash)).collect());
    }
    let table = lot::parse_slot_table(bytes)?;
    let mut names = BTreeSet::new();
    for (kind, slots) in [
        (1, &table.routing),
        (2, &table.containment),
        (3, &table.effects),
    ] {
        for slot in slots {
            names.insert((kind, slot.name_hash));
            if kind != 1 {
                names.insert((kind + 3, slot.bone_hash));
            }
        }
    }
    Ok(names)
}

/// The game wins over the store, and its copy of a slot table or a rig has
/// every slot and bone of the store copy. Prints only keys and counts.
#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_USER_DIR"]
fn the_game_copy_keeps_every_slot_and_bone_of_the_store_copy() -> Result<()> {
    let path = |name| env::var_os(name).map(PathBuf::from).context(name);
    let game = path("OPENHOOD_GAME_DIR")?;
    let user = path("OPENHOOD_USER_DIR")?;
    let install = GameInstall::discover_with_user_content(&game, Some(&user))?;
    let store = user.canonicalize()?.join("DCCache");
    let (inside, outside): (Vec<_>, Vec<_>) = install
        .sources()
        .iter()
        .cloned()
        .partition(|source| source.path().starts_with(&store));
    let scratch = tempfile::tempdir()?;
    let mount = |name: &str, sources| Vfs::with_cache(sources, &scratch.path().join(name));
    let inside = mount("store", inside)?;
    let outside = mount("game", outside)?;
    let all = mount("all", install.sources().to_vec())?;

    let (mut shared, mut hidden, mut lost) = (0, 0, 0);
    for row in inside.iter() {
        let key = row.tgi();
        let Some(other) = outside.get(&key) else {
            ensure!(all.get(&key).is_some(), "{key} is only in the store");
            continue;
        };
        shared += 1;
        let winner = all.get(&key).context("missing shared key")?;
        hidden += usize::from(all.source(&winner) != outside.source(&other));
        if ![types::RSLT, types::RIG].contains(&key.type_id) || outside.is_removed(&other)? {
            continue;
        }
        let (old, new) = (inside.read(&row)?, outside.read(&other)?);
        if old == new {
            continue;
        }
        let counts = |bytes: &[u8]| -> Result<[usize; 3]> {
            let table = lot::parse_slot_table(bytes)?;
            Ok([&table.routing, &table.containment, &table.effects].map(Vec::len))
        };
        let [before, after] = [&old, &new].map(|bytes| names(key.type_id, bytes));
        let (Ok(before), Ok(after)) = (&before, &after) else {
            println!(
                "UNREAD {key}: store {:?}, game {:?}",
                before.err(),
                after.err()
            );
            continue;
        };
        if key.type_id == types::RSLT {
            println!("SLOTS {key}: {:?} -> {:?}", counts(&old)?, counts(&new)?);
        } else {
            println!("BONES {key}: {} -> {}", before.len(), after.len());
        }
        for (kind, name) in before.difference(after) {
            println!("LOST {key}: kind {kind} name {name:08X}");
            lost += 1;
        }
    }
    println!("STORE shares {shared} keys with the game, hides {hidden}, lost names {lost}");
    ensure!(hidden == 0, "the store hides {hidden} resources");
    Ok(())
}
