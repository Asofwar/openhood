//! Basements that the tool digs under a house in Sunset Valley.

use std::path::Path;

use super::{
    outdoor_tests::{in_town, room, work, HOUSE, SIDE},
    price::RETURNED,
    *,
};
use crate::save_handles::position_is_outside_on_lot;
use oh_formats::catalog_wall;

const LEVEL: i32 = -1;

fn box_at([x, z]: [i32; 2]) -> impl Iterator<Item = [u32; 2]> {
    let tiles = (0..SIDE).flat_map(move |dx| (0..SIDE).map(move |dz| [x + dx, z + dz]));
    tiles.map(|at| at.map(|n| n as u32))
}

fn dig(package: &Arc<Package>, at: [i32; 2], enabled: bool) -> Result<Workspace> {
    let mut work = work(package)?;
    if enabled {
        work.dig_to(LEVEL)?;
    }
    for tile in box_at(at) {
        work.basement(tile, LEVEL, enabled)?;
    }
    Ok(work)
}

/// How many basement walls stand under the house.
fn walls(package: &Arc<Package>) -> Result<usize> {
    let standing = work(package)?.standing(LEVEL)?;
    let own = |key: &&Option<Tgi>| key.is_some_and(|key| key.instance == catalog_wall::BASEMENT);
    Ok(standing.values().filter(own).count())
}

fn floors(package: &Arc<Package>, at: [i32; 2]) -> Result<usize> {
    let mut work = work(package)?;
    let layer = work.layer(LEVEL)?;
    let mut count = 0;
    for tile in box_at(at) {
        for sector in 0..4 {
            count += usize::from(work.covering(tile, layer, sector)?.is_some());
        }
    }
    Ok(count)
}

fn price(change: &Change, package: &Arc<Package>) -> Result<f32> {
    let _mount = save_resource_scope::mount_saved_world(package.clone(), None, None)?;
    change.price(RETURNED, &|_| 0.)
}

fn dump(change: &Change, number: u32) -> Result<()> {
    if let Some(directory) = std::env::var_os("OPENHOOD_TEST_EDITS") {
        for Stream { key, after, .. } in &change.streams {
            let [kind, group] = [key.type_id, key.group];
            let name = format!("{number:02}_{kind:08X}_{group:08X}_{HOUSE:016X}");
            std::fs::write(Path::new(&directory).join(name), after)?;
        }
    }
    Ok(())
}

/// `OPENHOOD_TEST_EDITS` takes the streams for the renderer's
/// `a_basement_of_the_editor_has_walls_and_a_floor`.
#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_BOOT_SCRATCH"]
fn a_basement_is_a_room_with_walls_and_a_floor() -> Result<()> {
    in_town(|package| {
        let size = work(package)?.size.map(|n| n as i32);
        // Two boxes side by side in solid ground, away from the edge.
        let mut corners =
            (8..size[0] - 2 * SIDE - 1).flat_map(|x| (8..size[1] - SIDE - 1).map(move |z| [x, z]));
        let old = if work(package)?.levels[0] <= LEVEL {
            walls(package)?
        } else {
            0
        };
        let fits = |&at: &[i32; 2]| {
            let next = [at[0] + SIDE, at[1]];
            let pit = dig(package, at, true).and_then(Workspace::finish);
            let Ok(Some(pit)) = pit else { return false };
            let Ok(staged) = pit.staged(package) else {
                return false;
            };
            let both = dig(&staged, next, true).and_then(Workspace::finish);
            let both = both.ok().flatten().map(|edit| edit.staged(&staged));
            walls(&staged).ok() == Some(old + 16)
                && both.is_some_and(|all| all.is_ok_and(|all| walls(&all).ok() == Some(old + 24)))
        };
        let at = corners.find(fits).context("no place")?;
        let next = [at[0] + SIDE, at[1]];

        let change = dig(package, at, true)?.finish()?.context("no basement")?;
        let pit = change.staged(package)?;
        let layer = work(&pit)?.layer(LEVEL)? as i32;
        let id = room(&pit, at, layer)?.context("a divided basement")?;
        assert_ne!(id, 0);
        assert_eq!([walls(&pit)? - old, floors(&pit, at)?], [16, 64]);
        let list = bytes(&pit, lot::rooms::classification_key(HOUSE))?;
        let list = list.context("no list of rooms")?;
        assert!(!lot::rooms::ExteriorRooms::parse(&list)?.contains(id));
        let centre = at.map(|n| (n + SIDE / 2) as f32);
        let point = work(&pit)?.point(centre, LEVEL)?;
        assert!(!position_is_outside_on_lot(&pit, HOUSE, point)?);
        assert_eq!(price(&change, package)?, 400.);
        // Undo puts back the streams of the world.
        for stream in &change.streams {
            assert_eq!(stream.before, bytes(package, stream.key)?, "{}", stream.key);
        }
        assert!(dig(&pit, at, true)?.finish()?.is_none());

        // The wall between two basements goes, and they are one room.
        let change = dig(&pit, next, true)?.finish()?.context("no second")?;
        let both = change.staged(&pit)?;
        assert_eq!(walls(&both)? - old, 24);
        let ids = [room(&both, at, layer)?, room(&both, next, layer)?];
        assert!(ids[0].is_some_and(|id| id != 0) && ids[0] == ids[1]);

        // Filled ground closes the first one again and then leaves nothing.
        let change = dig(&both, next, false)?.finish()?.context("not filled")?;
        assert_eq!(price(&change, &both)?, -400. * RETURNED);
        let one = change.staged(&both)?;
        assert_eq!([walls(&one)? - old, floors(&one, next)?], [16, 0]);
        assert!(room(&one, at, layer)?.is_some_and(|id| id != 0));
        let change = dig(&one, at, false)?.finish()?.context("not filled")?;
        let none = change.staged(&one)?;
        assert_eq!([walls(&none)? - old, floors(&none, at)?], [0, 0]);
        assert_eq!(room(&none, at, layer)?, Some(0));

        // A basement of older saves has only its mark. Digging again mends it.
        let mut bare = dig(package, at, true)?;
        bare.dug.clear();
        let bare = bare.finish()?.context("no mark")?;
        dump(&bare, 1)?;
        let marked = bare.staged(package)?;
        assert_eq!(room(&marked, at, layer)?, Some(0));
        let change = dig(&marked, at, true)?.finish()?.context("not mended")?;
        assert_eq!(price(&change, &marked)?, 0.);
        let mended = change.staged(&marked)?;
        assert_eq!([walls(&mended)? - old, floors(&mended, at)?], [16, 64]);
        dump(
            &dig(package, at, true)?.finish()?.context("no basement")?,
            2,
        )?;
        eprintln!("The basement lies at {at:?}, its middle at {point:?}");
        Ok(())
    })
}
