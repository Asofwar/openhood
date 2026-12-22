//! The shapes that the original saved against those made from the same grids.

use std::time::{Duration, Instant};

use super::*;
use crate::route_search::planner::{
    portal_search::NodePoint, portal_state::PortalCheckCache, quadtree::CellWorld,
};
use oh_dbpf::Package;
use oh_formats::types;

fn saved_lots(mut each: impl FnMut(&Package, u64, LotGeometry)) {
    let package = Package::open(std::env::var_os("OPENHOOD_SAVED_LOT_NHD").unwrap()).unwrap();
    for entry in package.entries() {
        if entry.tgi.type_id == types::LOT_LOCATION {
            let bytes = package.read(entry).unwrap();
            let geometry = LotGeometry::read(&bytes).unwrap();
            each(&package, entry.tgi.instance, geometry);
        }
    }
}

/// An edit changes nothing on a lot but what was edited.
#[test]
#[ignore = "requires OPENHOOD_SAVED_LOT_NHD pointing to the P01 Aurora Skies save and OPENHOOD_GAME_DIR"]
fn the_saved_shapes_of_every_lot_fit_its_grids() {
    let mut differ = Vec::new();
    let mut longest = (Duration::ZERO, 0);
    let mut lots = 0;
    saved_lots(|package, id, mut geometry| {
        let saved = geometry.clone();
        let start = Instant::now();
        let levels = rebuild(&mut geometry, package, id);
        longest = longest.max((start.elapsed(), id));
        lots += 1;
        if levels.is_empty() {
            assert_eq!(geometry, saved, "{id:016X}");
        } else {
            differ.push((format!("{id:016X}"), levels));
        }
    });
    eprintln!("FITS lots={lots} longest={longest:X?} differ={differ:?}");
    // One quarter of an upper floor has a finish and support, but no shape.
    let differ: Vec<_> = differ.iter().map(|(_, levels)| levels.clone()).collect();
    assert_eq!((lots, differ), (84, vec![BTreeSet::from([1])]));
}

/// Takes every floor and wall away and lets the grids bring them back.
#[test]
#[ignore = "requires OPENHOOD_SAVED_LOT_NHD pointing to the P01 Aurora Skies save and OPENHOOD_GAME_DIR"]
fn floors_and_walls_made_anew_close_the_same_cells() {
    const STEP: f32 = 0.125;
    let cache = PortalCheckCache::new(None);
    let mut asked = 0_u32;
    let mut other = BTreeMap::<(bool, bool), u32>::new();
    saved_lots(|package, id, saved| {
        let mut geometry = saved.clone();
        let floors: Vec<i32> = geometry.levels().map(|level| level.floor).collect();
        for &level in &floors {
            for kind in [Kind::of(FLOOR), Kind::walls(false), Kind::walls(true)] {
                if geometry.position(level, kind).is_some() {
                    geometry.put(level, kind, 10, Vec::new());
                }
            }
        }
        rebuild(&mut geometry, package, id);
        let [left, bottom, right, top] = saved.placement.local_bounds();
        for level in floors {
            let steps = |from: f32, to: f32| {
                let count = ((to - from) / STEP) as u32;
                (0..count).map(move |i| from + (i as f32 + 0.5) * STEP)
            };
            for x in steps(left, right) {
                for z in steps(bottom, top) {
                    let open = |lot: &LotGeometry| {
                        let point = NodePoint { x, z, level };
                        let cell = lot.cell(point, &cache);
                        let cell = cell.unwrap_or_else(|_| panic!("{id:016X} {point:?}"));
                        cell.is_some_and(|cell| super::super::open_class(cell.class))
                    };
                    asked += 1;
                    let answers = (open(&saved), open(&geometry));
                    if answers.0 != answers.1 {
                        *other.entry(answers).or_default() += 1;
                    }
                }
            }
        }
    });
    eprintln!("ANEW asked={asked} saved_and_new_open={other:?}");
    // Posts where three walls meet, which the original has here and there.
    let wrong: u32 = other.values().sum();
    assert!(wrong < asked / 1000, "{wrong} of {asked}");
}
