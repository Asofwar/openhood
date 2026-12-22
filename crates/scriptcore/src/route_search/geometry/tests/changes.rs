use super::{at, CellWorld, Fixture, PlanParams, PortalCheckCache};
use crate::route_plan::Unsupported;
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
    geometry.shapes_mut()[0].groups[0] =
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
        own.shapes_mut()[0].groups[0] = oh_formats::lot_routing::ShapeGroup::new(vec![square]);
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

/// The original makes the floor when a shape registers there: class 12 and
/// the largest cost, until something covers the cell.
#[cfg(native_stubs)]
#[test]
fn an_arriving_owner_brings_a_floor_that_the_lot_lacks() {
    let mut lot = object_lot();
    let (mut geometry, _) = lot.register.extract(2).unwrap();
    let square = vec![[1.0, 1.0], [1.05, 1.0], [1.05, 1.05], [1.0, 1.05]];
    geometry.shapes_mut()[0].groups[0] = oh_formats::lot_routing::ShapeGroup::new(vec![square]);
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
