//! The shapes that the original saved against those made from the same grids.

use std::time::{Duration, Instant};

use super::{super::Node, *};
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

/// Takes every floor and wall away and lets the grids bring them back. The
/// class and the cost of a cell also depend on the wider copies.
#[test]
#[ignore = "requires OPENHOOD_SAVED_LOT_NHD pointing to the P01 Aurora Skies save and OPENHOOD_GAME_DIR"]
fn floors_and_walls_made_anew_close_the_same_cells() {
    const STEP: f32 = 0.125;
    let cache = PortalCheckCache::new(None);
    let mut cells = [0_u32; 3];
    let mut other = BTreeMap::<String, u32>::new();
    let mut worst = (0, 0);
    let mut copies = 0;
    saved_lots(|package, id, saved| {
        let mut geometry = saved.clone();
        let floors: Vec<i32> = geometry.levels().map(|level| level.floor).collect();
        for &level in &floors {
            for kind in [Kind::of(FLOOR), Kind::walls(false), Kind::walls(true)] {
                if geometry.position(level, kind).is_some() {
                    geometry.put(level, kind, 10, Vec::new());
                }
            }
            copies += check_copies(&geometry, level);
        }
        rebuild(&mut geometry, package, id);
        for &level in &floors {
            check_copies(&geometry, level);
        }
        let [left, bottom, right, top] = saved.placement.local_bounds();
        let mut wrong = 0;
        for level in floors {
            let steps = |from: f32, to: f32| {
                let count = ((to - from) / STEP) as u32;
                (0..count).map(move |i| from + (i as f32 + 0.5) * STEP)
            };
            for x in steps(left, right) {
                for z in steps(bottom, top) {
                    let answer = |lot: &LotGeometry| {
                        let point = NodePoint { x, z, level };
                        let cell = lot.cell(point, &cache);
                        let cell = cell.unwrap_or_else(|_| panic!("{id:016X} {point:?}"));
                        cell.map_or((-1, 0.), |cell| (cell.class, cell.cost))
                    };
                    let (old, new) = (answer(&saved), answer(&geometry));
                    let closed = !super::super::open_class(old.0);
                    let kind = if closed {
                        0
                    } else {
                        1 + usize::from(old.1 > 1.)
                    };
                    cells[kind] += 1;
                    if old != new {
                        wrong += 1;
                        *other.entry(format!("{old:?} {new:?}")).or_default() += 1;
                    }
                }
            }
        }
        worst = worst.max((wrong, id));
    });
    let wrong: u32 = other.values().sum();
    eprintln!(
        "ANEW closed_open_dear={cells:?} copies={copies} wrong={wrong} worst={worst:X?} {other:?}"
    );
    assert!(copies > 0);
    // Posts where three walls meet, which the original has here and there. The
    // lot with the most of them has some hundred thousand cells.
    assert!(worst.0 <= 500, "{worst:X?}");
}

/// The entries of a level that have cells.
fn shown(level: &Level) -> BTreeSet<u32> {
    let mut found = BTreeSet::new();
    let mut next = vec![0];
    while let Some(node) = next.pop() {
        match level.nodes.get(node) {
            Some(Node::Branch(children)) => {
                let children = children.iter().filter(|&&child| child != 0);
                next.extend(children.map(|&child| child as usize));
            }
            Some(Node::Leaf { range, .. }) => {
                found.extend(level.masks[range.clone()].iter().map(|m| m.level_index));
            }
            None => {}
        }
    }
    found
}

/// Each wall and floor shape has one wider copy, which is filled when the shape
/// is. An empty one has no cells. Returns the number of copies.
fn check_copies(geometry: &LotGeometry, level: i32) -> usize {
    let floor = geometry.levels().find(|floor| floor.floor == level);
    let floor = floor.unwrap();
    let mut copies = 0;
    for kind in [Kind::of(FLOOR), Kind::walls(false), Kind::walls(true)] {
        let Some(id) = geometry.position(level, kind) else {
            continue;
        };
        let shape = geometry.register.shape(id).unwrap();
        let filled = shape.groups.iter().any(|group| !group.contours.is_empty());
        let mut paddings = Vec::new();
        for (at, entry) in floor.entries.iter().enumerate() {
            let record = geometry.register.record(entry.geometry_id).unwrap();
            if entry.geometry_id != id && record.proxy_target != Some(id) {
                continue;
            }
            assert_eq!(entry.metadata & 0x200 != 0, filled);
            assert!(filled || !shown(floor).contains(&(at as u32)));
            if let GeometryData::Proxy { padding, .. } = record.data {
                paddings.push(padding);
            }
        }
        assert_eq!(paddings, [MARGIN]);
        copies += 1;
    }
    copies
}
