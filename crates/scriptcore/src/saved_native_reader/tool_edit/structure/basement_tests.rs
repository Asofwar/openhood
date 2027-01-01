//! Basements that the tool digs under a house in Sunset Valley.

use std::path::Path;

use super::{
    outdoor_tests::{in_town, room, work, HOUSE, SIDE},
    price::RETURNED,
    *,
};
use crate::save_handles::position_is_outside_on_lot;
use oh_formats::{catalog_foundation, catalog_wall};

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

/// The package with a pool put on the box or taken from it.
fn pool(package: &Arc<Package>, at: [i32; 2], product: Option<Tgi>) -> Result<Arc<Package>> {
    let mut work = work(package)?;
    let level = work.water_level(LEVEL + 1)?;
    for tile in box_at(at) {
        work.deck(tile, level, 15, product)?;
    }
    work.finish()?
        .context("no change of the pool")?
        .staged(package)
}

fn dug(package: &Arc<Package>, at: [i32; 2], enabled: bool) -> Result<Arc<Package>> {
    let change = dig(package, at, enabled)?.finish()?;
    change.context("no change of the basement")?.staged(package)
}

/// The products of the walls on the side of the box with the lower x.
fn side(package: &Arc<Package>, [x, z]: [i32; 2]) -> Result<Vec<Option<Tgi>>> {
    let standing = work(package)?.standing(LEVEL)?;
    let ends = (z..z + SIDE).map(|z| [[2 * x, 2 * z], [2 * x, 2 * z + 2]]);
    let walls = ends.map(|[a, b]| standing.get(&rooms::ordered(a, b)).copied().flatten());
    Ok(walls.collect())
}

/// A basement and the place of a pool that touches it.
struct Neighbours {
    water: Tgi,
    at: [i32; 2],
    next: [i32; 2],
    /// The lot with only the basement, and with only the pool.
    pit: Arc<Package>,
    alone: Arc<Package>,
    /// The walls between both that belong to the basement and to the pool.
    own: Vec<Option<Tgi>>,
    rim: Vec<Option<Tgi>>,
}

fn with_neighbours(test: impl FnOnce(Neighbours) -> Result<()>) -> Result<()> {
    in_town(|package| {
        let vfs = crate::resources::player_vfs()?;
        let water = vfs.iter_type(catalog_foundation::TYPE).find(|entry| {
            let data = vfs.read(entry);
            data.is_ok_and(|data| catalog_foundation::kind(&data) == Ok(pools::POOL))
        });
        let water = water.context("no pool")?.tgi();
        let size = work(package)?.size.map(|n| n as i32);
        let mut corners =
            (8..size[0] - 2 * SIDE - 1).flat_map(|x| (8..size[1] - SIDE - 1).map(move |z| [x, z]));
        let old = if work(package)?.levels[0] <= LEVEL {
            walls(package)?
        } else {
            0
        };
        // Two boxes in solid ground, each of which gets a whole wall.
        let (at, next, pit) = corners
            .find_map(|at| {
                let next = [at[0] + SIDE, at[1]];
                let pit = dug(package, at, true).ok()?;
                let both = dug(&pit, next, true).ok()?;
                let counts = [walls(&pit).ok()?, walls(&both).ok()?];
                (counts == [old + 16, old + 24]).then_some((at, next, pit))
            })
            .context("no place")?;
        let own = vec![
            Some(Tgi {
                type_id: catalog_wall::TYPE,
                group: 0,
                instance: catalog_wall::BASEMENT,
            });
            SIDE as usize
        ];
        let alone = pool(package, next, Some(water))?;
        let rim = side(&alone, next)?;
        assert!(rim.iter().all(|wall| wall.is_some()) && rim != own);
        test(Neighbours {
            water,
            at,
            next,
            pit,
            alone,
            own,
            rim,
        })
    })
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_BOOT_SCRATCH"]
fn a_pool_built_against_a_basement_stays_closed_without_it() -> Result<()> {
    with_neighbours(|lot| {
        let (at, next) = (lot.at, lot.next);
        let both = pool(&lot.pit, next, Some(lot.water))?;
        assert_eq!(side(&both, next)?, lot.own);
        let layer = work(&both)?.layer(LEVEL)? as i32;
        let filled = dug(&both, at, false)?;
        assert_eq!(side(&filled, next)?, lot.rim);
        assert!(room(&filled, next, layer)?.is_some_and(|id| id != 0));
        assert_eq!(room(&filled, at, layer)?, Some(0));
        // The same when its own ground is dug too.
        assert_eq!(side(&dug(&both, next, true)?, next)?, lot.rim);
        Ok(())
    })
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_BOOT_SCRATCH"]
fn a_basement_dug_against_a_pool_stays_closed_without_it() -> Result<()> {
    with_neighbours(|lot| {
        let (at, next) = (lot.at, lot.next);
        let both = dug(&lot.alone, at, true)?;
        assert_eq!(side(&both, next)?, lot.rim);
        let layer = work(&both)?.layer(LEVEL)? as i32;
        let dry = pool(&both, next, None)?;
        assert_eq!(side(&dry, next)?, lot.own);
        assert!(room(&dry, at, layer)?.is_some_and(|id| id != 0));
        assert_eq!(room(&dry, next, layer)?, Some(0));
        Ok(())
    })
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_BOOT_SCRATCH"]
fn a_basement_below_the_deepest_level_is_free() -> Result<()> {
    in_town(|package| {
        let mut work = work(package)?;
        assert!(work.dig_to(-5).is_err());
        for tile in box_at([8, 8]) {
            work.basement(tile, -5, true)?;
        }
        let change = work.finish()?.context("no mark")?;
        assert_eq!(price(&change, package)?, 0.);
        Ok(())
    })
}
