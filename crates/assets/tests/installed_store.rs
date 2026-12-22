//! What the store content of the player shares with the installed game.

use std::{collections::BTreeSet, env, path::PathBuf};

use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::{
    lot::{self, StaticSlot},
    rig, types,
};
use oh_vfs::{GameInstall, Vfs};

/// The treadmill, whose containment slot the game binds to another bone of
/// the same rig: the only binding of a store copy that the game does not have.
const REBOUND: [(Tgi, u32); 1] = [(
    Tgi {
        type_id: types::RSLT,
        group: 0,
        instance: 0x4a5e_ec23_a419_4282,
    },
    0xd0de_ca8e,
)];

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

/// Names of the slots that stand elsewhere in the second table.
fn moved(before: &[u8], after: &[u8]) -> Result<Vec<u32>> {
    let (before, after) = (
        lot::parse_slot_table(before)?,
        lot::parse_slot_table(after)?,
    );
    let mut moved = Vec::new();
    for (old, new) in [
        (&before.routing, &after.routing),
        (&before.containment, &after.containment),
        (&before.effects, &after.effects),
    ] {
        let place = |slot: &StaticSlot| (slot.name_hash, slot.matrix, slot.offset);
        moved.extend(
            old.iter()
                .filter(|slot| !new.iter().any(|other| place(other) == place(slot)))
                .map(|slot| slot.name_hash),
        );
    }
    Ok(moved)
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

    let (mut shared, mut hidden, mut unread) = (0, 0, 0);
    let (mut lost, mut rebound) = (Vec::new(), Vec::new());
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
            unread += 1;
            continue;
        };
        if key.type_id == types::RSLT {
            println!("SLOTS {key}: {:?} -> {:?}", counts(&old)?, counts(&new)?);
            for name in moved(&old, &new)? {
                println!("MOVED {key}: slot {name:08X}");
            }
        } else {
            println!("BONES {key}: {} -> {}", before.len(), after.len());
        }
        for &(kind, name) in before.difference(after) {
            println!("LOST {key}: kind {kind} name {name:08X}");
            // The kinds above three are the bones to which slots are bound.
            if kind > 3 {
                rebound.push((key, name));
            } else {
                lost.push((key, name));
            }
        }
    }
    println!(
        "STORE shares {shared} keys with the game, hides {hidden}, unread {unread}, lost names {}, rebound {}",
        lost.len(),
        rebound.len()
    );
    ensure!(hidden == 0, "the store hides {hidden} resources");
    ensure!(unread == 0, "{unread} copies cannot be read");
    ensure!(lost.is_empty(), "the game copy lacks {lost:X?}");
    ensure!(
        rebound.iter().all(|pair| REBOUND.contains(pair)),
        "the game copy binds slots to other bones: {rebound:X?}"
    );
    Ok(())
}
