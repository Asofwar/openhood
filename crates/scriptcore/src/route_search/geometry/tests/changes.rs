use super::{at, CellWorld, Fixture, PlanParams, PortalCheckCache, PortalGoal};
use crate::route_plan::Unsupported;
use crate::route_search::geometry::{
    flood::FloodCells,
    layout,
    quadtree::{self, CellStart},
    Level, LotGeometry, Node, Square,
};
use crate::route_search::planner::tunnels::{TunnelFootprint, EDGE, LOCK, TUNNEL};

fn tunnel() -> TunnelFootprint {
    TunnelFootprint {
        id: 501,
        lot_id: 73,
        kind: TUNNEL,
        level: -1,
        cost: 2.0,
        class: 0,
        polygon: [[0.0, 0.0], [0.32, 0.0], [0.32, 0.32], [0.0, 0.32]],
    }
}

#[test]
fn adding_a_tunnel_refines_the_last_metre_into_sixty_four_cells() {
    let g = Fixture::default().geometry();
    let mut cache = PortalCheckCache::new(Some(PlanParams::default()));
    let probe = |x, cache: &PortalCheckCache| g.cell(at(x, 0.24), cache).unwrap().unwrap();
    let unchanged = probe(0.32, &cache);
    assert_eq!((unchanged.class, unchanged.size), (12, 8.0));
    cache.footprints.push(tunnel());
    let quarter = probe(0.08, &cache);
    assert_eq!((quarter.class, quarter.cost, quarter.size), (0, 2.0, 0.25));
    assert!(quarter.tunnel);
    let fringe = probe(0.32, &cache);
    assert_eq!((fringe.class, fringe.size), (0, 0.125));
    assert_eq!(probe(0.375, &cache).class, 12);
    assert!(!probe(-0.0001, &cache).tunnel);
    cache.flags = 1 << 19;
    assert_eq!(probe(0.32, &cache).class, 12);
    cache.flags = 0;
    cache.footprints[0].class = 8;
    let locked = probe(0.32, &cache);
    assert_eq!(locked.class, 8);
    assert_eq!(g.obstacles(locked, &cache).unwrap(), [(19, 501, 73)]);
    cache.footprints.clear();
    assert_eq!(probe(0.32, &cache), unchanged);
}

#[test]
fn insertion_keeps_prior_whole_leaf_masks_and_filters_locks_by_intersection() {
    let mut f = Fixture::default();
    let floor = f.shape(7, 10, 0, 1.0, 0);
    let wall = f.shape(3, 5, 9, 1.0, 0);
    f.leaf(0x00ff_fff8, &[(floor, u64::MAX), (wall, u64::MAX)]);
    let g = f.geometry();
    let mut cache = PortalCheckCache::default();
    cache.footprints.push(tunnel());
    cache.footprints.push(TunnelFootprint {
        id: 502,
        kind: LOCK,
        polygon: [[0.25, 0.0], [0.4, 0.0], [0.4, 0.32], [0.25, 0.32]],
        ..tunnel()
    });
    let before = g.cell(at(0.16, 0.16), &cache).unwrap().unwrap();
    let after = g.cell(at(0.32, 0.16), &cache).unwrap().unwrap();
    assert_eq!((before.class, before.tunnel, before.lock), (0, true, false));
    assert_eq!((after.class, after.tunnel, after.lock), (0, true, true));
    assert_eq!(g.cell(at(6.0, 0.02), &cache).unwrap().unwrap().class, 9);
    assert_eq!(g.obstacles(before, &cache).unwrap(), [(5, 102, 73)]);
    cache.ignored.push(501);
    assert_eq!(g.cell(at(0.16, 0.16), &cache).unwrap().unwrap().class, 9);
}

#[test]
fn insertion_keeps_the_partial_masks_of_a_saved_metre() {
    let mut f = Fixture::default();
    let floor = f.shape(7, 10, 0, 1.0, 0);
    let wall = f.shape(3, 5, 9, 1.0, 0);
    for quarter in [0b1000, 0b1000, 0b0001] {
        f.branch(quarter);
    }
    f.leaf(0, &[(floor, u64::MAX), (wall, 0x0101_0101_0101_0101)]);
    let g = f.geometry();
    let mut cache = PortalCheckCache::default();
    let classes = |cache: &PortalCheckCache| {
        [(0.06, 0.6), (0.2, 0.6), (0.6, 0.6)]
            .map(|(x, z)| g.cell(at(x, z), cache).unwrap().unwrap().class)
    };
    assert_eq!(classes(&cache), [9, 0, 0]);
    cache.footprints.push(TunnelFootprint {
        kind: LOCK,
        class: 8,
        polygon: [[0.5, 0.5], [0.8, 0.5], [0.8, 0.8], [0.5, 0.8]],
        ..tunnel()
    });
    let [strip, beside, _] = classes(&cache);
    assert_eq!([strip, beside], [9, 0]);
    assert!(g.cell(at(0.6, 0.6), &cache).unwrap().unwrap().lock);
}

#[test]
fn four_equal_partial_leaves_merge_into_their_own_quarters() {
    let mut f = Fixture::default();
    let floor = f.shape(7, 10, 0, 1.0, 0);
    let wall = f.shape(3, 5, 9, 1.0, 0);
    let object = f.shape(3, 5, 8, 1.0, 0);
    for quarter in [0b1000, 0b0001] {
        f.branch(quarter);
    }
    f.branch(0b1111);
    // Every metre has a wall over its first quarter and one removed object.
    for _ in 0..4 {
        f.leaf(
            0x00ff_ff00,
            &[
                (floor, u64::MAX),
                (wall, 0x0303_0303_0303_0303),
                (object, u64::MAX),
            ],
        );
    }
    let mut g = f.geometry();
    g.update(
        &[103].into(),
        &Default::default(),
        &Default::default(),
        &Default::default(),
    );
    let cache = PortalCheckCache::default();
    let cell = |x: f32, z: f32| {
        let cell = g.cell(at(1.0 + x, 1.0 + z), &cache).unwrap().unwrap();
        (cell.class, cell.size)
    };
    assert_eq!([cell(0.1, 0.1), cell(0.4, 0.1)], [(9, 0.25), (0, 0.25)]);
    assert_eq!(cell(0.6, 0.6), (0, 0.5));
    // Only the first quarter decides which squares count as homogeneous, so
    // one cell speaks for each of the other three.
    for (x, z) in [(1.6, 0.1), (0.6, 1.6), (1.6, 1.6)] {
        assert_eq!(cell(x, z), (9, 1.0));
    }
}

/// The leaf that `path` leads to from the root: its header and its entries.
fn leaf_at(level: &Level, path: &[usize]) -> (u32, Vec<(u32, u64)>) {
    let node = path.iter().fold(0, |node, &quadrant| {
        let Node::Branch(children) = &level.nodes[node] else {
            panic!("no branch above {path:?}");
        };
        children[quadrant] as usize
    });
    let Node::Leaf { header, range } = &level.nodes[node] else {
        panic!("no leaf at {path:?}");
    };
    let masks = &level.masks[range.clone()];
    let entries = masks.iter().map(|item| (item.level_index, item.mask));
    (*header, entries.collect())
}

/// The leaf of 2 m at (1, 1) that four equal leaves merge into when object 2
/// goes: a floor, a partial wall and object 3.
fn merged_leaf() -> (Level, Square) {
    let mut f = Fixture::default();
    let floor = f.shape(7, 10, 0, 1.0, 0);
    let wall = f.shape(3, 5, 9, 1.0, 0);
    let objects = [8, 7].map(|class| f.shape(3, 5, class, 1.0, 0));
    for quarter in [0b1000, 0b0001, 0b1111] {
        f.branch(quarter);
    }
    for _ in 0..4 {
        let whole = |index| (index, u64::MAX);
        let wall = (wall, 0x0303_0303_0303_0303);
        f.leaf(
            0x00ff_ff00,
            &[whole(floor), wall, whole(objects[0]), whole(objects[1])],
        );
    }
    let g = f.geometry();
    let mut level = Level::clone(&g.levels[0]);
    level.remove_groups(&[false, false, true]);
    (level, g.root_square())
}

/// The wall of [`merged_leaf`] in all four quarters, and the squares that
/// the first quarter leaves homogeneous.
const MERGED_WALL: u64 = 0x1111_1111_1111_1111;
const MERGED_HEADER: u32 = 0x00ff_eee0;

#[test]
fn a_removal_from_a_merged_leaf_keeps_its_homogeneous_squares() {
    let (mut level, _) = merged_leaf();
    let whole = |index| (index, u64::MAX);
    let wall = (1, MERGED_WALL);
    assert_eq!(
        leaf_at(&level, &[0, 3]),
        (MERGED_HEADER, vec![whole(0), wall, whole(3)])
    );
    level.remove_groups(&[false, false, false, true]);
    assert_eq!(
        leaf_at(&level, &[0, 3]),
        (MERGED_HEADER, vec![whole(0), wall])
    );
    // Without the wall every square is homogeneous again.
    level.remove_groups(&[false, true]);
    assert_eq!(leaf_at(&level, &[0, 3]), (0x00ff_fff8, vec![whole(0)]));
}

#[test]
fn an_insertion_into_a_merged_leaf_keeps_or_spreads_its_partial_masks() {
    let square = |from: f32, to: f32| {
        let corners = vec![[from, from], [to, from], [to, to], [from, to]];
        crate::route_search::geometry::edit::group(vec![corners])
    };
    let (mut level, root) = merged_leaf();
    let mut split = level.clone();
    let (header, mut entries) = leaf_at(&level, &[0, 3]);
    level.add_group(root, 2, &square(0.5, 3.5), 0.0);
    entries.push((2, u64::MAX));
    assert_eq!(leaf_at(&level, &[0, 3]), (header, entries));

    // A shape over one part divides the leaf. The wall then fills all four.
    split.add_group(root, 2, &square(1.1, 1.4), 0.0);
    let whole = [0, 1, 3].map(|index| (index, u64::MAX));
    let (_, entries) = leaf_at(&split, &[0, 3, 0]);
    assert_eq!(entries[..3], whole);
    assert_eq!(entries[3].0, 2);
    assert!(entries.len() == 4 && entries[3].1 != u64::MAX);
    for quadrant in 1..4 {
        let expected = (0x00ff_fff8, whole.to_vec());
        assert_eq!(leaf_at(&split, &[0, 3, quadrant]), expected);
    }
}

#[test]
fn merged_leaves_merge_again_and_halve_their_masks_twice() {
    let mut f = Fixture::default();
    let floor = f.shape(7, 10, 0, 1.0, 0);
    let wall = f.shape(3, 5, 9, 1.0, 0);
    let object = f.shape(3, 5, 8, 1.0, 0);
    f.branch(0b1000);
    f.branch(0b1111);
    for _ in 0..4 {
        f.branch(0b1111);
        for _ in 0..4 {
            f.leaf(
                0x00ff_ff00,
                &[
                    (floor, u64::MAX),
                    (wall, 0x0f0f_0f0f_0f0f_0f0f),
                    (object, u64::MAX),
                ],
            );
        }
    }
    let mut level = Level::clone(&f.geometry().levels[0]);
    level.remove_groups(&[false, false, true]);
    // Four columns of a metre are two of 2 m, and one of 4 m.
    let entries = vec![(floor, u64::MAX), (wall, 0x5555_5555_5555_5555)];
    assert_eq!(leaf_at(&level, &[0]), (0x00ff_cce0, entries));
}

#[test]
fn relocating_an_exit_replaces_the_saved_mask_without_marking_a_tunnel() {
    let mut fixture = Fixture::default();
    let saved = fixture.shape(3, 18, 0, 1.0, 0xA00);
    fixture.leaf(0, &[(saved, 1)]);
    let geometry = fixture.geometry();
    let mut cache = PortalCheckCache::new(Some(PlanParams::default()));
    cache.flags = 1 << 19;
    let sample = |point, cache: &PortalCheckCache| geometry.cell(point, cache).unwrap().unwrap();
    let old = at(-0.5, -0.5);
    let new = at(0.01, 0.01);
    assert_eq!(sample(old, &cache).class, 0);
    cache.removed_footprints.push(101);
    cache.footprints.push(TunnelFootprint {
        id: 101,
        kind: EDGE,
        cost: 1.0,
        ..tunnel()
    });
    assert_eq!(sample(old, &cache).class, 12);
    let exit = sample(new, &cache);
    assert_eq!((exit.class, exit.cost), (0, 1.0));
    assert!(!exit.tunnel && !exit.lock);
}

#[test]
fn existing_owner_reuses_the_saved_mask_until_removed() {
    let mut f = Fixture::default();
    let saved = f.shape(3, 19, 8, 2.0, 0xA00);
    f.leaf(0, &[(saved, 1)]);
    let g = f.geometry();
    let mut cache = PortalCheckCache::default();
    cache.footprints.push(TunnelFootprint {
        id: 101,
        ..tunnel()
    });
    let old = at(-0.5, -0.5);
    assert_eq!(g.cell(old, &cache).unwrap().unwrap().class, 0);
    cache.footprints[0].class = 8;
    assert_eq!(g.cell(old, &cache).unwrap().unwrap().class, 8);
    cache.footprints.clear();
    cache.removed_footprints.push(101);
    let cleared = g.cell(old, &cache).unwrap().unwrap();
    assert_eq!((cleared.class, cleared.size), (12, 8.0));
    cache.footprints.push(TunnelFootprint {
        id: 101,
        ..tunnel()
    });
    assert_eq!(g.cell(old, &cache).unwrap().unwrap().class, 12);
    assert_eq!(g.cell(at(0.01, 0.01), &cache).unwrap().unwrap().class, 0);
}

pub(crate) fn object_lot() -> super::LotGeometry {
    let mut f = Fixture::default();
    let ground = f.shape(7, 10, 0, 1.0, 0);
    let object = f.shape(4, 1, 1, 4.0, 0);
    // Replace its zero group count before the type-specific two-byte tail.
    let count = f.shapes.len() - 6;
    let mut group = Vec::new();
    super::words(&mut group, [1, 0, 0, 0, 0, 0]);
    group.push(1);
    f.shapes.splice(count..count + 4, group);
    let proxy = f.proxy(2, u64::MAX, true);
    f.leaf(
        0x00ff_fff8,
        &[(ground, u64::MAX), (object, u64::MAX), (proxy, u64::MAX)],
    );
    f.geometry()
}

#[test]
fn slot_checks_see_the_rebuilt_contour_through_both_the_shape_and_its_proxy() {
    use crate::route_search::{world::SavedSearchWorld, world_lot::tests::lot_package};
    use oh_world::native_objects::NativeObjects;

    let objects = NativeObjects::from_saved([]).unwrap();
    let package = lot_package(0.0, [0, 0]);
    let mut world = SavedSearchWorld::new(&objects, &package, [0x77], None, &|_, _| None).unwrap();
    let mut lot = Fixture::default().lot();
    let mut changed = object_lot();
    let square = vec![[1.0, 1.0], [1.5, 1.0], [1.5, 1.5], [1.0, 1.5]];
    changed.update(
        &Default::default(),
        &Default::default(),
        &Default::default(),
        &[(2, vec![square.clone()])].into(),
    );
    lot.geometry = Some(changed);
    world.portals = vec![(0x77, lot)].into();
    for index in [2, 3] {
        let handle = world.footprint_handle(0x77, index).unwrap();
        assert_eq!(
            world.route_shape(handle).unwrap().groups[0].contours[0],
            square
        );
    }
    let handle = world.footprint_handle(0x77, 2).unwrap();
    assert_eq!(
        world.route_shape_intersects(handle, 0, [0.5, 1.25], [1.75, 1.25], 0.0),
        Ok(true)
    );

    let mut stale = object_lot();
    stale.update(
        &Default::default(),
        &[102].into(),
        &Default::default(),
        &Default::default(),
    );
    let mut lot = Fixture::default().lot();
    lot.geometry = Some(stale);
    world.portals = vec![(0x77, lot)].into();
    for index in [2, 3] {
        let handle = world.footprint_handle(0x77, index).unwrap();
        assert_eq!(world.route_shape(handle), Err(Unsupported));
    }
}

#[test]
fn removing_an_owner_also_removes_proxies_without_changing_the_saved_tree() {
    let lot = object_lot();
    let mut changed = lot.clone();
    let cache = PortalCheckCache::default();
    changed.update(
        &[102].into(),
        &Default::default(),
        &Default::default(),
        &Default::default(),
    );
    let point = at(0.04, 0.04);
    assert_eq!(lot.cell(point, &cache).unwrap().unwrap().class, 8);
    assert_eq!(changed.cell(point, &cache).unwrap().unwrap().class, 0);
    assert_eq!(changed.entries(-1).unwrap().len(), 1);
    assert!(changed.footprint(102, -1).unwrap().is_none());
}

#[test]
fn replaced_groups_rebuild_proxy_masks_and_keep_cloned_lots_independent() {
    let lot = object_lot();
    let mut updated = lot.clone();
    let mut cache = PortalCheckCache::default();
    cache.footprints.push(tunnel());
    let point = at(1.02, 1.02);
    assert_eq!(lot.cell(point, &cache).unwrap().unwrap().class, 8);
    let polygon = vec![[1.0, 1.0], [1.05, 1.0], [1.05, 1.05], [1.0, 1.05]];
    updated.update(
        &Default::default(),
        &Default::default(),
        &Default::default(),
        &[(2, vec![polygon.clone()])].into(),
    );
    let active = updated.cell(point, &cache).unwrap().unwrap();
    assert_eq!(active.class, 8);
    assert_eq!(
        updated.obstacles(active, &cache).unwrap(),
        [(1, 102, 73), (1, !102, 73)]
    );
    assert_eq!(
        updated.cell(at(3.0, 2.0), &cache).unwrap().unwrap().class,
        0
    );
    assert_eq!(lot.cell(at(3.0, 2.0), &cache).unwrap().unwrap().class, 8);
    assert_eq!(
        updated.footprint(102, -1).unwrap().unwrap().groups[0].contours,
        [polygon]
    );
}

#[test]
fn unavailable_outline_and_empty_outline_have_different_meanings() {
    let lot = object_lot();
    let mut stale = lot.clone();
    stale.update(
        &Default::default(),
        &[102].into(),
        &Default::default(),
        &Default::default(),
    );
    assert_eq!(
        stale.cell(at(1.0, 1.0), &PortalCheckCache::default()),
        Err(Unsupported)
    );
    crate::route_search::unreadable::clear();
    assert_eq!(stale.footprint(102, -1), Err(Unsupported));
    assert_eq!(
        crate::route_search::unreadable::suffix(),
        " unreadable_shape=0000000000000066"
    );
    let mut empty = lot.clone();
    empty.update(
        &Default::default(),
        &Default::default(),
        &Default::default(),
        &[(2, vec![])].into(),
    );
    assert_eq!(
        empty
            .cell(at(1.0, 1.0), &PortalCheckCache::default())
            .unwrap()
            .unwrap()
            .class,
        0
    );
}

#[test]
fn an_unbuildable_outline_only_invalidates_its_own_owner() {
    let lot = object_lot();
    let mut updated = lot.clone();
    let polygon = vec![[1.0, 1.0], [1.05, 1.0], [1.05, 1.05], [1.0, 1.05]];
    // The ground shape has no cached group to replace.
    updated.update(
        &Default::default(),
        &Default::default(),
        &Default::default(),
        &[(1, vec![polygon.clone()]), (2, vec![polygon.clone()])].into(),
    );
    assert_eq!(
        updated.footprint(102, -1).unwrap().unwrap().groups[0].contours,
        [polygon]
    );
    assert_eq!(updated.footprint(101, -1), Err(Unsupported));
}

/// An object that stands on the lot without a readable outline.
#[test]
fn an_unknown_owner_refuses_the_cells_it_may_touch() {
    let base = object_lot();
    let mut cache = PortalCheckCache::new(Some(PlanParams::default()));
    let far = at(0.75, 0.75);
    let near = at(3.0, 3.0);
    let known = base.cell(far, &cache).unwrap();
    let mut lot = base.clone();
    lot.mark_unknown(&[(900, Some(([3.25, 3.25], 1.0)), None)]);
    assert_eq!(lot.cell(near, &cache), Err(Unsupported));
    #[cfg(native_stubs)]
    {
        assert_eq!(lot.unreadable_owner(near, &cache), Some(900));
        assert_eq!(lot.unreadable_owner(far, &cache), None);
    }
    assert_eq!(
        lot.cell(far, &cache).unwrap().map(|c| (c.class, c.cost)),
        known.map(|c| (c.class, c.cost))
    );
    // A query that ignores the object, or is made by it, still answers.
    cache.ignored.push(900);
    assert!(lot.cell(near, &cache).is_ok());
    let own = PortalCheckCache::new(Some(PlanParams {
        router: 900,
        ..PlanParams::default()
    }));
    let cell = lot.cell(near, &own).unwrap().unwrap();
    // The pass that lists the obstacles starts inside the circle as well.
    let listed = base.obstacles(base.cell(near, &own).unwrap().unwrap(), &own);
    assert!(listed.is_ok());
    assert_eq!(lot.obstacles(cell, &own), listed);
    assert_eq!(lot.obstacles(cell, &cache), listed);
    // Off the lot nothing changes; without a reach the whole lot is unknown.
    let mut outside = base.clone();
    outside.mark_unknown(&[(900, Some(([90.0, 90.0], 1.0)), None)]);
    assert_eq!(outside, base);
    cache.ignored.clear();
    // The lot has floor -1 only. Its cells stay, and the floors without
    // tables refuse near the owner.
    let mut above = base.clone();
    above.mark_unknown(&[(900, Some(([3.25, 3.25], 1.0)), Some([0, 1]))]);
    assert_eq!(above.levels, base.levels);
    let probe = |floor, at| {
        let probe = crate::route_search::world_candidate::Probe::Circle { at, radius: 0.1 };
        above.active_footprints_in(floor, probe, false, &cache)
    };
    assert!(probe(-1, [3.0, 3.0]).is_ok());
    for floor in [0, 1] {
        assert_eq!(probe(floor, [3.0, 3.0]), Err(Unsupported));
        assert_eq!(probe(floor, [0.75, 0.75]), Ok(Vec::new()));
    }
    assert_eq!(probe(2, [3.0, 3.0]), Ok(Vec::new()));
    let mut anywhere = base;
    anywhere.mark_unknown(&[(900, None, None)]);
    assert_eq!(anywhere.cell(far, &cache), Err(Unsupported));
    assert_eq!(anywhere.cell(near, &cache), Err(Unsupported));
}

#[cfg(native_stubs)]
#[test]
fn a_footprint_probe_names_the_unknown_owner_it_meets() {
    use crate::route_search::{unreadable, world_candidate::Probe};

    let mut lot = object_lot();
    lot.mark_unknown(&[(900, Some(([3.25, 3.25], 1.0)), None)]);
    let probe = |at| {
        unreadable::clear();
        let probe = Probe::Circle { at, radius: 0.1 };
        let found = lot.active_footprints_in(-1, probe, false, &PortalCheckCache::default());
        (found.is_ok(), unreadable::suffix())
    };
    assert_eq!(probe([0.75, 0.75]), (true, String::new()));
    let named = " unreadable_shape=0000000000000384".to_owned();
    assert_eq!(probe([3.0, 3.0]), (false, named));
}

/// Each floor of an object has its own shape, and so its own cells.
#[test]
fn rebuilt_outlines_of_two_floors_reach_the_cells_of_their_own_floor() {
    let mut f = Fixture::default();
    let ground = f.shape(7, 10, 0, 1.0, 0);
    let square = [[4.0, 1.0], [4.5, 1.0], [4.5, 1.5], [4.0, 1.5]];
    f.object_shape(1, &[&square]);
    f.object_shape(1, &[&square]);
    f.leaf(0x00ff_fff8, &[(ground, u64::MAX)]);
    let mut lot = f.geometry();
    // The ground shape and one of the object's shapes on each floor.
    let mut upper = crate::route_search::geometry::Level::clone(&lot.levels[0]);
    upper.floor = 0;
    upper.entries.remove(1);
    lot.levels.push(std::sync::Arc::new(upper));
    std::sync::Arc::make_mut(&mut lot.levels[0])
        .entries
        .remove(2);
    let outline = |x: f32| vec![vec![[x, 1.0], [x + 0.5, 1.0], [x + 0.5, 1.5], [x, 1.5]]];
    lot.update(
        &Default::default(),
        &Default::default(),
        &Default::default(),
        &[(2, outline(1.0)), (3, outline(3.0))].into(),
    );
    let class = |x, level| {
        let point = super::NodePoint { x, z: 1.27, level };
        let cell = lot.cell(point, &PortalCheckCache::default());
        cell.unwrap().unwrap().class
    };
    let classes = [-1, 0].map(|level| [class(1.27, level), class(3.27, level)]);
    assert_eq!(classes, [[8, 0], [0, 8]]);
}

/// It left the cells of its shape, but the shape itself is still unknown.
#[test]
fn an_unplaced_owner_only_refuses_where_it_may_be_now() {
    let mut lot = object_lot();
    lot.update(
        &Default::default(),
        &[102].into(),
        &[102].into(),
        &Default::default(),
    );
    lot.mark_unknown(&[(102, Some(([3.25, 3.25], 0.5)), None)]);
    let cache = PortalCheckCache::default();
    assert_eq!(lot.cell(at(0.04, 0.04), &cache).unwrap().unwrap().class, 0);
    assert_eq!(lot.cell(at(3.0, 3.0), &cache), Err(Unsupported));
    assert_eq!(lot.footprint(102, -1), Err(Unsupported));
}

#[cfg(native_stubs)]
#[test]
fn an_owner_on_another_level_leaves_its_old_floor() {
    let mut lot = object_lot();
    let mut upper = crate::route_search::geometry::Level::clone(&lot.levels[0]);
    upper.floor = 0;
    upper.entries.clear();
    upper.nodes.clear();
    upper.masks.clear();
    lot.levels.push(std::sync::Arc::new(upper));
    let polygon = vec![[1.0, 1.0], [1.05, 1.0], [1.05, 1.05], [1.0, 1.05]];
    lot.update(
        &[102].into(),
        &Default::default(),
        &Default::default(),
        &Default::default(),
    );
    let (mut geometry, _) = lot.register.extract(2).unwrap();
    geometry.shape_mut(1).unwrap().groups[0] =
        oh_formats::lot_routing::ShapeGroup::new(vec![polygon.clone()]);
    let entry = |geometry_id| {
        (
            0,
            oh_formats::lot_routing::LevelGeometryRef {
                geometry_id,
                metadata: 0,
            },
        )
    };
    let settled = crate::saved_world_routing::Settled {
        lot: 0x77,
        level: 0,
        geometry,
        entries: vec![entry(1)],
    };
    lot.settle([&settled].into_iter());
    let cache = PortalCheckCache::default();
    let on = |level| super::NodePoint {
        x: 1.02,
        z: 1.02,
        level,
    };
    assert_eq!(lot.cell(on(-1), &cache).unwrap().unwrap().class, 0);
    assert!(lot.footprint(102, -1).unwrap().is_none());
    let above = lot.cell(on(0), &cache).unwrap().unwrap();
    assert_eq!(above.class, 8);
    assert_eq!(lot.obstacles(above, &cache).unwrap(), [(1, 102, 73)]);
    assert_eq!(
        lot.footprint(102, 0).unwrap().unwrap().groups[0].contours,
        [polygon]
    );
}

/// A created object has a shape of its own on each floor.
#[cfg(native_stubs)]
#[test]
fn an_arriving_owner_closes_the_cells_of_each_shape_on_its_own_floor() {
    let mut lot = object_lot();
    let mut upper = crate::route_search::geometry::Level::clone(&lot.levels[0]);
    upper.floor = 0;
    upper.entries.clear();
    upper.nodes.clear();
    upper.masks.clear();
    lot.levels.push(std::sync::Arc::new(upper));
    let moved = [102].into();
    let none = Default::default();
    lot.update(&moved, &none, &none, &Default::default());
    let mut geometry = oh_formats::lot_routing::Geometry::default();
    let mut entries = Vec::new();
    for (floor, x) in [(-1, 1.0), (0, 3.0)] {
        let square = vec![[x, 1.0], [x + 0.05, 1.0], [x + 0.05, 1.05], [x, 1.05]];
        let (mut own, _) = lot.register.extract(2).unwrap();
        own.shape_mut(1).unwrap().groups[0] =
            oh_formats::lot_routing::ShapeGroup::new(vec![square]);
        let geometry_id = geometry.append(&own) + 1;
        let metadata = 0;
        entries.push((
            floor,
            oh_formats::lot_routing::LevelGeometryRef {
                geometry_id,
                metadata,
            },
        ));
    }
    let settled = crate::saved_world_routing::Settled {
        lot: 0x77,
        level: -1,
        geometry,
        entries,
    };
    lot.settle([&settled].into_iter());
    let closed = |x, floor| {
        let square = [[x, 1.0], [x + 0.05, 1.0], [x + 0.05, 1.05], [x, 1.05]];
        let cache = PortalCheckCache::default();
        let probe = crate::route_search::world_candidate::Probe::Convex(&square);
        let hits = lot.active_footprints_in(floor, probe, false, &cache);
        hits.unwrap().iter().any(|&(_, owner)| owner == 102)
    };
    let found = [-1, 0].map(|floor| [closed(1.0, floor), closed(3.0, floor)]);
    assert_eq!(found, [[true, false], [false, true]]);
}

#[cfg(native_stubs)]
const CONTOUR: [[f32; 2]; 4] = [[0.5, 0.5], [1.0, 0.5], [1.0, 1.0], [0.5, 1.0]];

/// Class and cost of the cell at `x` for a Sim, on a floor with this contour.
#[cfg(native_stubs)]
fn beside(
    contour: &crate::saved_world_routing::Settled,
    x: f32,
    router: u64,
    primary: u64,
) -> (i8, f32) {
    let mut fixture = Fixture::on_floor(0);
    let floor = fixture.shape(7, 10, 0, 1.0, 0);
    fixture.leaf(0x00ff_fff8, &[(floor, u64::MAX)]);
    let mut lot = fixture.geometry();
    lot.arrive(contour);
    let mut cache = PortalCheckCache::new(Some(PlanParams {
        path_type: 0x104,
        router,
    }));
    cache.options = Some(crate::route_search::options::RouteOptions {
        primary,
        secondary: 0,
    });
    let point = super::NodePoint {
        x,
        z: 0.75,
        level: 0,
    };
    let cell = lot.cell(point, &cache).unwrap().unwrap();
    (cell.class, cell.cost)
}

#[test]
#[cfg(native_stubs)]
fn a_contour_around_a_sim_makes_its_cells_dear_without_closing_them() {
    let outline = vec![CONTOUR.to_vec()];
    let contour = crate::saved_world_routing::Settled::around_sim(102, (0x77, 0), outline, true);
    let cell = |x, router| beside(&contour, x, router, 0);
    assert_eq!(cell(0.75, 7), (1, 100_000.0));
    // A route that people block does not pass a standing Sim.
    assert_eq!(beside(&contour, 0.75, 7, 4).0, 8);
    // The reference reaches 0.123 m farther than the outline.
    assert_eq!(cell(1.1, 7), (1, 100_000.0));
    assert_eq!(cell(1.4, 7), (0, 1.0));
    // The Sim does not stand in its own way.
    assert_eq!(cell(0.75, 102), (0, 1.0));
}

/// The scripts ask for such a contour where a Sim sits or a pet lies.
#[test]
#[cfg(native_stubs)]
fn a_contour_that_is_not_high_stays_open_where_people_block() {
    let outline = vec![CONTOUR.to_vec()];
    let contour = crate::saved_world_routing::Settled::around_sim(102, (0x77, 0), outline, false);
    let cell = |x, router| beside(&contour, x, router, 0);
    assert_eq!(cell(0.75, 7), (1, 100_000.0));
    assert_eq!(beside(&contour, 0.75, 7, 4), (1, 5_000.0));
    // It has no reference that would reach farther.
    assert_eq!(cell(1.1, 7), (0, 1.0));
    assert_eq!(cell(0.75, 102), (0, 1.0));
}

#[test]
#[cfg(native_stubs)]
fn a_private_contour_costs_its_own_object_only() {
    let outline = vec![CONTOUR.to_vec()];
    let contour = crate::saved_world_routing::Settled::private(102, (0x77, 0), outline, 35.0);
    let cell = |x, router| beside(&contour, x, router, 0);
    assert_eq!(cell(0.75, 7), (0, 1.0));
    assert_eq!(cell(0.75, 102), (1, 35.0));
    assert_eq!(cell(1.1, 102), (0, 1.0));
}

/// The original makes the floor when a shape registers there: class 12 and
/// the largest cost, until something covers the cell.
#[cfg(native_stubs)]
#[test]
fn an_arriving_owner_brings_a_floor_that_the_lot_lacks() {
    let mut lot = object_lot();
    let (mut geometry, _) = lot.register.extract(2).unwrap();
    let square = vec![[1.0, 1.0], [1.05, 1.0], [1.05, 1.05], [1.0, 1.05]];
    geometry.shape_mut(1).unwrap().groups[0] =
        oh_formats::lot_routing::ShapeGroup::new(vec![square]);
    let entry = oh_formats::lot_routing::LevelGeometryRef {
        geometry_id: 1,
        metadata: 0,
    };
    let settled = crate::saved_world_routing::Settled {
        lot: 0x77,
        level: 3,
        geometry,
        entries: vec![(3, entry)],
    };
    let before = lot.levels.clone();
    lot.settle([&settled].into_iter());
    assert_eq!(lot.levels[..1], before[..]);
    let cache = PortalCheckCache::default();
    let on = |x, level| super::NodePoint { x, z: 1.02, level };
    let owner = |x, level| lot.footprint_owner(on(x, level), &cache);
    assert_eq!(owner(1.02, 3), Some(102));
    assert_eq!(owner(3.0, 3), None);
    let open = lot.cell(on(3.0, 3), &cache).unwrap().unwrap();
    assert_eq!((open.class, open.cost), (12, f32::MAX));
    assert_eq!(lot.cell(on(1.02, 2), &cache), Ok(None));
}

impl crate::route_search::geometry::LotGeometry {
    /// The first object of the lot found around the point.
    #[cfg(native_stubs)]
    fn footprint_owner(&self, at: super::NodePoint, cache: &PortalCheckCache) -> Option<u64> {
        let probe = crate::route_search::world_candidate::Probe::Circle {
            at: [at.x, at.z],
            radius: 0.05,
        };
        let found = self.active_footprints_in(at.level, probe, false, cache);
        found.unwrap().first().map(|&(_, owner)| owner)
    }
}

/// Only a lot that was saved before its ground was needed gets it so.
#[test]
#[cfg(native_stubs)]
fn the_ground_of_a_lot_costs_what_its_materials_do() {
    let mut fixture = Fixture::on_floor(0);
    let floor = fixture.shape(7, 10, 0, 1.0, 0);
    fixture.leaf(0x00ff_fff8, &[(floor, u64::MAX)]);
    let mut lot = fixture.geometry();
    let cost = |lot: &super::LotGeometry, x| {
        let point = super::NodePoint {
            x,
            z: 0.75,
            level: 0,
        };
        let cell = lot.cell(point, &PortalCheckCache::default());
        let cell = cell.unwrap().unwrap();
        (cell.class, cell.cost)
    };
    let saved = lot.clone();
    lot.draw_ground(&crate::saved_world_routing::LotGround {
        cost: 1.0,
        patches: vec![crate::saved_world_routing::GroundPatch {
            material: 13,
            cost: 2.5,
            contour: CONTOUR.to_vec(),
        }],
    });
    assert_eq!([0.75, 1.4].map(|x| cost(&lot, x)), [(0, 2.5), (0, 1.0)]);
    assert_eq!(cost(&saved, 0.75), (0, 1.0));
    let id = lot.levels[0].entries.last().unwrap().geometry_id;
    let shape = lot.register.shape(id).unwrap();
    assert_eq!((shape.selector(), shape.options), (22, 13));
    assert_eq!((shape.lot, shape.owner), (lot.placement.id(), 0x1605));
    assert_eq!(lot.register.record(id).unwrap().kind, 9);
}

/// The goals that a search with the kept shape of the floor reaches one by
/// one, which must be those of a search that asks the tree for each square.
fn reached(g: &LotGeometry, cache: &PortalCheckCache) -> Vec<usize> {
    let goals: Vec<_> = (0..32 * 32)
        .map(|index| PortalGoal {
            point: at(
                (index % 32) as f32 * 0.25 - 0.9,
                (index / 32) as f32 * 0.25 - 0.9,
            ),
            size: 1.0,
            ..PortalGoal::default()
        })
        .collect();
    let point = goals[0].point;
    let start = [CellStart {
        point,
        probe: point,
    }];
    assert_eq!(
        g.connected(cache, &goals[0], &goals),
        quadtree::plain::flood(g, cache, &start, &goals)
    );
    let search = |index: &usize| {
        let goal = &goals[*index..=*index];
        let focus = goal[0].point;
        let (mut kept, mut plain) = (Vec::new(), Vec::new());
        let mut cells = FloodCells::new(g, cache);
        let answer = quadtree::search(&mut cells, cache, &start, focus, 1.0, goal, Some(&mut kept));
        assert_eq!(
            answer,
            quadtree::plain::search(g, cache, &start, focus, 1.0, goal, Some(&mut plain))
        );
        assert_eq!(kept, plain);
        answer.unwrap().is_some()
    };
    (0..goals.len()).step_by(37).filter(search).collect()
}

#[test]
fn searches_share_the_shape_of_a_floor_until_the_lot_changes() {
    let mut f = Fixture::default();
    let floor = f.shape(7, 10, 0, 1.0, 0);
    let wall = f.shape(3, 5, 9, 1.0, 0);
    // The third column of eight is a wall over the whole depth.
    let column = 0x0404_0404_0404_0404;
    f.leaf(0, &[(floor, u64::MAX), (wall, column)]);
    let g = f.geometry();
    let known = |g: &LotGeometry| {
        let level = g.levels.first().unwrap();
        let layout = layout::take(level, g.root_square());
        let squares = layout.known();
        layout::keep(layout);
        squares
    };
    let cache = PortalCheckCache::default();
    assert_eq!(known(&g), 0);
    let before = reached(&g, &cache);
    let squares = known(&g);
    assert!(squares > 0);
    // Other rights share the shape, not the classes.
    let mut passing = PortalCheckCache::new(Some(PlanParams::default()));
    passing.ignored.push(102);
    let through = reached(&g, &passing);
    assert!(through.len() > before.len());
    // A changed lot has another shape, and the first keeps its own.
    let mut edited = g.clone();
    let none = Default::default();
    edited.update(&[102].into(), &none, &none, &Default::default());
    assert_eq!(known(&edited), 0);
    assert_eq!(reached(&edited, &cache), through);
    assert_eq!(reached(&g, &cache), before);
    assert!(known(&g) >= squares);
    // The last copy of a floor changes in place only without a kept shape.
    drop(g);
    edited.mark_unknown(&[(7, None, None)]);
    assert_eq!(known(&edited), 0);
    assert_eq!(
        edited.connected(&cache, &goal(), &[goal()]),
        Err(Unsupported)
    );
}

fn goal() -> PortalGoal {
    PortalGoal {
        point: at(0.0, 0.0),
        size: 1.0,
        ..PortalGoal::default()
    }
}
