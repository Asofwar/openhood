use std::{path::Path, sync::Arc};

use anyhow::Context;

use super::*;
use crate::{
    route_search::world_lot::tests::lot_package,
    save_handles::new_game,
    save_resource_scope::mount_saved_world,
    saved_native_reader::{rooms, SavedLotBinding, SavedNativeReader},
};
use oh_world::native_objects::NativeObjects;

const LEVEL: Stand = (
    0,
    NativeTransform {
        position: [0.; 3],
        rotation: [0., 0., 0., 1.],
        parent: None,
    },
);

fn orders(rugs: &Rugs) -> Vec<(u64, u16)> {
    let rows = rugs.rows.iter();
    rows.map(|row| (row.rug.id, row.rug.order)).collect()
}

/// The overlaps of the rugs with these numbers.
fn meets(id: u64, _: i8, others: &[u64]) -> Option<Vec<u64>> {
    const PAIRS: [[u64; 2]; 3] = [[1, 2], [2, 3], [1, 5]];
    let over = |other: u64| PAIRS.contains(&[id.min(other), id.max(other)]);
    Some(others.iter().copied().filter(|&o| over(o)).collect())
}

#[test]
fn a_later_rug_lies_on_those_it_overlaps_and_sinks_when_one_goes() {
    let mut rugs = Rugs::default();
    rugs.lay(1, [0, 0, 4, 4], LEVEL, &meets);
    rugs.lay(2, [3, 0, 7, 4], LEVEL, &meets);
    rugs.lay(3, [6, 0, 9, 4], LEVEL, &meets);
    // It is on a tile of the third one, but does not reach it.
    rugs.lay(4, [8, 0, 12, 4], LEVEL, &meets);
    // This one is on another level.
    rugs.lay(5, [0, 0, 4, 4], (1, LEVEL.1), &meets);
    assert_eq!(orders(&rugs), [(1, 0), (2, 1), (3, 2), (4, 0), (5, 0)]);

    // The third one does not touch the first, but sinks with the second.
    rugs.lift(0, &meets);
    assert_eq!(orders(&rugs), [(2, 0), (3, 1), (4, 0), (5, 0)]);

    // Moved back, the first one is the last that was laid.
    rugs.lay(1, [0, 0, 4, 4], LEVEL, &meets);
    assert_eq!(orders(&rugs).last(), Some(&(1, 1)));
}

#[test]
fn only_rugs_are_followed_and_the_last_move_counts() {
    let mut touched = Touched::default();
    touched.learn(&[1, 2]);
    for guid in [1, 7, 2, 1, 1] {
        touched.touch(guid);
    }
    assert_eq!(touched.moved, [2, 1]);
}

#[test]
fn a_cleared_lot_does_not_keep_the_mark_of_an_unreadable_list() -> Result<()> {
    const LOT: u64 = 0x77;
    let _guard = crate::saved_native_reader::TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let binding = SavedLotBinding {
        id: LOT,
        editable: 1,
        reserved: 0,
    };
    let _mounted = SavedNativeReader::mount(
        NativeObjects::from_saved(Vec::new())?,
        [],
        Vec::new(),
        57,
        vec![binding],
        HashMap::new(),
        None,
    )?;
    let package = lot_package(0., [0; 2]).with_overlay([(key(LOT), Some(vec![9]))])?;
    let _world = mount_saved_world(Arc::new(package), None, None)?;
    let saved = || {
        let mut saved = BTreeMap::new();
        save_resources(&mut saved);
        saved.remove(&key(LOT))
    };
    let lay = |id| {
        let mut readers = READERS.lock().unwrap();
        let order = &mut readers.active.as_mut().unwrap().rug_order;
        let rugs = order.lots.get_mut(&LOT).unwrap();
        rugs.lay(id, [0, 0, 1, 1], LEVEL, &meets);
    };
    assert_eq!(saved(), None);
    lay(1);
    assert_eq!(saved(), None, "the unreadable list stays");
    rooms::demolition::bulldoze(LOT, false, false);
    lay(2);
    let rows = managers::rugs(&saved().context("the list is not saved")?)?;
    assert_eq!(rows.last().map(|rug| rug.id), Some(2));
    Ok(())
}

/// The lists that the original wrote into its worlds, against the outlines and
/// the order found here. Then the lower rug of a pair moves and goes on top.
/// Set `OPENHOOD_TEST_WORLD` to part of a file name to look at only those.
#[test]
#[ignore = "requires OPENHOOD_GAME_DIR, OPENHOOD_USER_DIR and OPENHOOD_BOOT_SCRATCH"]
fn the_rugs_of_the_installed_worlds_keep_their_order() -> Result<()> {
    let _guard = crate::saved_native_reader::TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    crate::resources::configure_for_tests()?;
    let game = std::env::var_os("OPENHOOD_GAME_DIR").context("OPENHOOD_GAME_DIR")?;
    let mut paths = Vec::new();
    new_game::tests::worlds(Path::new(&game), &mut paths)?;
    paths.sort();
    let only = std::env::var("OPENHOOD_TEST_WORLD").unwrap_or_default();
    let mut moved = 0;
    for path in paths {
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        if name.contains(&only) {
            eprintln!("RUGS {name}");
            moved += usize::from(look_at_world(&path, &name)?);
        }
    }
    assert_ne!(moved, 0, "no rug lies on another one");
    Ok(())
}

/// Whether the world has a rug that lies on another one.
fn look_at_world(path: &Path, name: &str) -> Result<bool> {
    let package = Arc::new(Package::open(path)?);
    let objects = crate::save_slot::SAVE_OBJECTS_KEY;
    let entry = package.entries().iter().find(|entry| entry.tgi == objects);
    let bytes = package.read(entry.context("no script graph")?)?;
    let graph = oh_formats::save_objects::parse(&bytes)?;
    let _world = new_game::stage(&package, Some(name), &graph)?;
    let identity = Some(crate::world_name::for_world(&package, name)?);
    let _mount = crate::save_resource_scope::mount_saved_world(package.clone(), identity, None)?;
    let mut pair = None;
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        // The load has looked for the rugs before.
        footsteps::update_rugs(reader);
        let clock = std::time::Instant::now();
        settle(reader, &package);
        eprintln!("RUGS settled in {:?}", clock.elapsed());
        let clock = std::time::Instant::now();
        settle(reader, &package);
        eprintln!("RUGS settled again in {:?}", clock.elapsed());
        let [mut all, mut added, mut unseen, mut tile_misses, mut order_misses] = [0; 5];
        let reader = &*reader;
        for (&lot, rugs) in &reader.rug_order.lots {
            let entries = package.entries().iter();
            let mut entry = entries.filter(|entry| entry.tgi == key(lot));
            let saved = match entry.next() {
                Some(entry) => managers::rugs(&package.read(entry)?)?,
                None => Vec::new(),
            };
            let rows: Vec<_> = rugs.rows.iter().map(|row| row.rug).collect();
            // What the save lists stays as it is, before all that it lacks.
            assert_eq!(rows[..saved.len()], saved, "lot {lot:016X}");
            added += rows.len() - saved.len();
            for (index, row) in rugs.rows.iter().enumerate().take(saved.len()) {
                all += 1;
                let rug = row.rug;
                let Some((level, _)) = row.stand else {
                    unseen += 1;
                    continue;
                };
                let found = tiles(reader, &package, rug.id, level);
                if found != Some(rug.tiles) || level != i32::from(rug.level) {
                    tile_misses += 1;
                    eprintln!("RUGS tiles lot={lot:016X} level={level} {found:?} {rug:?}");
                }
                let order = rugs.order(index, &meets_on(reader, &package, lot));
                if order != Some(rug.order) {
                    order_misses += 1;
                    eprintln!("RUGS order lot={lot:016X} {order:?} {rug:?}");
                }
                if rug.order > 0 && pair.is_none() {
                    let under = rugs.rows[..index].iter().map(|row| row.rug);
                    let mut under = under.filter(|r| r.level == rug.level && r.order == 0);
                    pair = under
                        .find(|r| {
                            let meets = meets_on(reader, &package, lot);
                            meets(rug.id, rug.level, &[r.id]).is_some_and(|m| !m.is_empty())
                        })
                        .map(|lower| (lot, lower.id, rug.id));
                }
            }
        }
        eprintln!(
            "RUGS listed={all} added={added} unseen={unseen} \
             other tiles={tile_misses} other order={order_misses}"
        );
    }
    let Some((lot, lower, upper)) = pair else {
        return Ok(false);
    };
    let number = |id: u64| {
        let mut rows = of_lot(lot).into_iter();
        rows.find(|rug| rug.id == id).map(|rug| rug.order)
    };
    let was = [lower, upper].map(number);
    let (revision, _) = snapshot(0);
    assert_eq!(snapshot(revision), (revision, Vec::new()));
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        let handle = reader.world.handle_for_guid(lower).unwrap();
        let [x, y, z] = reader.world.world_pose(lower).unwrap().position;
        super::super::motion::set_position(reader, lower, handle, [x + 0.01, y, z]).unwrap();
    }
    let now = [lower, upper].map(number);
    eprintln!("RUGS lot={lot:016X} lower and upper {was:?}, after a move of the lower {now:?}");
    assert!(was[0] < was[1] && now[0] > now[1]);
    assert_eq!(of_lot(lot).last().map(|rug| rug.id), Some(lower));
    assert_ne!(snapshot(revision).0, revision);
    let mut saved = BTreeMap::new();
    save_resources(&mut saved);
    assert_eq!(managers::rugs(&saved[&key(lot)])?, of_lot(lot));
    Ok(true)
}
