//! The list of outdoor rooms after edits of houses in Sunset Valley.

use std::path::Path;

use super::*;
use crate::{save_handles::position_is_outside_on_lot, saved_native_reader::TEST_WORLD};

/// A house without a style of an automatic roof.
pub(super) const HOUSE: u64 = 0x6C11_001B_A3DC_4EF0;
pub(super) const SIDE: i32 = 4;

pub(super) fn in_town(test: impl FnOnce(&Arc<Package>) -> Result<()>) -> Result<()> {
    extern "system" fn no_xml(_: *const u8, _: usize, _: *const u16) -> *mut std::ffi::c_void {
        std::ptr::null_mut()
    }
    let _world = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    crate::resources::oh_xml_enable(Some(no_xml));
    let world = std::env::var_os("OPENHOOD_TEST_TOWN").map_or_else(
        || -> Result<_> {
            let game = std::env::var_os("OPENHOOD_GAME_DIR").context("no game")?;
            let worlds = Path::new(&game).join("GameData/Shared/NonPackaged/Worlds");
            Ok(worlds.join("Sunset Valley.world"))
        },
        |path| Ok(path.into()),
    )?;
    test(&Arc::new(Package::open(world)?))
}

fn listed(package: &Package, lot: u64) -> Result<Vec<u8>> {
    bytes(package, lot::rooms::classification_key(lot))?.context("no list of rooms")
}

pub(super) fn work(package: &Arc<Package>) -> Result<Workspace> {
    let raw = bytes(
        package,
        Tgi {
            type_id: types::LOT_LOCATION,
            group: 0,
            instance: HOUSE,
        },
    )?;
    let plot = oh_formats::lot_routing::parse(&raw.context("no location")?)?.placement();
    Workspace::over(package.clone(), plot)
}

/// The room of every quarter of the box, or `None` if it has several.
pub(super) fn room(package: &Package, [x, z]: [i32; 2], layer: i32) -> Result<Option<i16>> {
    let raw = bytes(package, lot::rooms::resource_key(HOUSE))?.context("no rooms")?;
    let grid = lot::rooms::parse(&raw)?;
    let layer = u32::try_from(layer)?;
    let mut ids = (0..SIDE * SIDE * 4).map(|part| {
        let [tile, sector] = [part / 4, part % 4];
        let tile = [x + tile / SIDE, z + tile % SIDE];
        grid.room_in_sector(tile, layer, sector as usize)
    });
    let first = ids.next().flatten();
    Ok(first.filter(|_| ids.all(|id| id == first)))
}

/// A new room without a ceiling is outdoors until it gets one, and undo puts
/// the list of the world back.
#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_BOOT_SCRATCH"]
fn a_new_room_is_outdoors_until_it_is_covered() -> Result<()> {
    in_town(|package| {
        let base = work(package)?;
        let level = 0;
        let lowest = base.levels[0];
        let layer = level - lowest;
        let corners = (1..base.size[0] as i32 - SIDE - 1)
            .flat_map(|x| (1..base.size[1] as i32 - SIDE - 1).map(move |z| [x, z]));
        let near = |[x, z]: [i32; 2]| base.nearest_wall([x as f32, z as f32], level).ok();
        let (.., product) = corners.clone().find_map(near).context("no wall")?;
        let mut built = None;
        let bare = corners.filter(|&at| matches!(room(package, at, layer), Ok(Some(0))));
        for at @ [x, z] in bare.take(12) {
            let mut work = work(package)?;
            let [right, back] = [x + SIDE, z + SIDE];
            let ring = [[x, z], [right, z], [right, back], [x, back], [x, z]];
            for pair in ring.windows(2) {
                work.wall(pair[0], pair[1], level, Some(product))?;
            }
            let change = work.finish()?.context("nothing built")?;
            let staged = change.staged(package)?;
            let id = room(&staged, at, layer)?.context("a divided box")?;
            let centre = [x, z].map(|n| (n + SIDE / 2) as f32);
            let point = base.point(centre, level)?;
            let rooms = listed(&staged, HOUSE)?;
            if lot::rooms::ExteriorRooms::parse(&rooms)?.contains(id) {
                assert_ne!(id, 0);
                built = Some((at, id, point, change, staged));
                break;
            }
        }
        let (at, id, point, change, staged) = built.context("no new room is outdoors")?;
        assert!(position_is_outside_on_lot(&staged, HOUSE, point)?);
        let key = lot::rooms::classification_key(HOUSE);
        let list = change.streams.iter().find(|stream| stream.key == key);
        let list = list.context("the edit leaves the list alone")?;
        assert_eq!(list.before, Some(listed(package, HOUSE)?));

        // A floor on the next level is its ceiling.
        let mut work = work(&staged)?;
        for tile in 0..SIDE * SIDE {
            let tile = [at[0] + tile / SIDE, at[1] + tile % SIDE].map(|n| n as u32);
            work.floor(tile, level + 1, 15, Some(product))?;
        }
        let ceiling = work.finish()?.context("no ceiling")?;
        let closed = ceiling.staged(&staged)?;
        let rooms = listed(&closed, HOUSE)?;
        assert!(!lot::rooms::ExteriorRooms::parse(&rooms)?.contains(id));
        assert!(!position_is_outside_on_lot(&closed, HOUSE, point)?);
        if let Some(directory) = std::env::var_os("OPENHOOD_TEST_EDITS") {
            for stream in &change.streams {
                let Tgi { type_id, group, .. } = stream.key;
                let name = format!("01_{type_id:08X}_{group:08X}_{HOUSE:016X}");
                std::fs::write(Path::new(&directory).join(name), &stream.after)?;
            }
            eprintln!("The box stands at {at:?}, its middle at {point:?}");
        }
        Ok(())
    })
}

/// The rule gives the lists that the original saved with its own worlds.
/// `OPENHOOD_TEST_TOWN` names another world than Sunset Valley.
#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_BOOT_SCRATCH"]
fn the_rule_agrees_with_the_saved_worlds() -> Result<()> {
    in_town(|package| {
        let entries = package.entries().iter();
        let lots = entries.filter(|entry| entry.tgi.type_id == types::LDES && entry.has_stream());
        let (mut same, mut other) = (0, Vec::new());
        let start = std::time::Instant::now();
        let mut slowest = std::time::Duration::ZERO;
        for id in lots.map(|entry| entry.tgi.instance) {
            let begun = std::time::Instant::now();
            match exterior::update(package, id) {
                Ok(None) => same += 1,
                Ok(Some(_)) => other.push(format!("{id:016X}")),
                Err(error) => other.push(format!("{id:016X}: {error:#}")),
            }
            slowest = slowest.max(begun.elapsed());
        }
        let spent = start.elapsed();
        eprintln!("{same} lots agree, not {other:?}; {spent:?}, at most {slowest:?}");
        assert!(same > 75 && other.len() <= 2, "{other:?}");
        Ok(())
    })
}
