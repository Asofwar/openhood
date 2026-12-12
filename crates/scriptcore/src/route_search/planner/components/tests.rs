use std::cell::{Cell, RefCell};
use std::sync::Arc;

use super::super::portal_state::PlanParams;
use super::*;

#[derive(Clone, Copy, Default)]
enum Terrain {
    #[default]
    Open,
    Closed,
    Rings,
    LongRange,
    Retry,
    NoTree,
}

type SearchCall = (u32, Vec<CellStart>, NodePoint, f32, usize);

#[derive(Default)]
struct Map {
    terrain: Terrain,
    probes: Cell<usize>,
    calls: RefCell<Vec<SearchCall>>,
    target: Option<usize>,
    fail: bool,
    blocked: bool,
}

fn at(x: f32, z: f32) -> NodePoint {
    NodePoint { x, z, level: 0 }
}

fn goal(x: f32, weight: f32) -> PortalGoal {
    PortalGoal {
        point: at(x, 0.0),
        size: weight,
        ..PortalGoal::default()
    }
}

impl ComponentWorld for Map {
    fn configure(&self, _: &mut PortalCheckCache) {}
    fn area(&self, p: NodePoint) -> Result<u16, Unsupported> {
        Ok(if p.x < -0.1 || p.z > 0.45 { 2 } else { 1 })
    }

    fn cell_class(
        &self,
        cache: &PortalCheckCache,
        p: NodePoint,
    ) -> Result<Option<i8>, Unsupported> {
        self.probes.set(self.probes.get() + 1);
        let open = match self.terrain {
            Terrain::Open | Terrain::NoTree => true,
            Terrain::Closed => false,
            Terrain::Rings => p.z > 0.45 || p.x > 0.45,
            Terrain::LongRange => p.z > 127.0 || p.x > 150.0,
            Terrain::Retry => cache.flags & RELAXED == 0 || p.x > 0.4,
        };
        Ok(Some(if open { 13 } else { 2 }))
    }

    fn has_tree(&self, _: i32) -> bool {
        !matches!(self.terrain, Terrain::NoTree)
    }

    fn query_state(
        &self,
        _: &mut PortalCheckCache,
        _: &PortalObject,
        _: bool,
    ) -> Result<u32, Unsupported> {
        Ok(if self.blocked { LOCKED } else { 2 })
    }

    fn saved_class(&self, _: u64, _: i32) -> Result<Option<i8>, Unsupported> {
        Ok(Some(0))
    }

    fn search_cells(
        &self,
        cache: &PortalCheckCache,
        starts: &[CellStart],
        focus: NodePoint,
        weight: f32,
        records: &[PortalGoal],
        cells: Option<&mut Vec<super::super::quadtree::Cell>>,
    ) -> Result<Option<(usize, Vec<PlanNode>)>, Unsupported> {
        self.calls
            .borrow_mut()
            .push((cache.flags, starts.to_vec(), focus, weight, records.len()));
        if self.fail && cache.flags & RELAXED != 0 {
            return Err(Unsupported);
        }
        if matches!(self.terrain, Terrain::Retry) && cache.flags & RELAXED == 0 {
            return Ok(None);
        }
        if let Some(cells) = cells {
            cells.push(super::super::quadtree::Cell::default());
        }
        Ok(self.target.map(|i| (i, vec![PlanNode::default()])))
    }
}

fn request(goals: &[PortalGoal]) -> Query<'_> {
    Query {
        start: at(0.0, 0.0),
        focus: at(8.0, 0.0),
        weight: 1.0,
        goals,
        any_area: false,
        strict: false,
    }
}

fn run(map: &Map, cache: &mut PortalCheckCache, q: Query<'_>) -> Result<Outcome, Unsupported> {
    search(map, &LotConnectivity::default(), cache, q)
}

#[test]
fn first_matching_ring_cell_preserves_the_requested_position() {
    let map = Map {
        terrain: Terrain::Rings,
        target: Some(0),
        ..Map::default()
    };
    let mut cache = PortalCheckCache::default();
    let goals = [goal(3.0, 3.0)];
    let result = run(&map, &mut cache, request(&goals)).unwrap();
    assert_eq!(result.status, 0);
    let calls = map.calls.borrow();
    let origin = calls[0].1[0];
    assert_eq!(origin.point, at(0.0, 0.0));
    assert_eq!(origin.probe.x, 0.5);
    assert!(origin.probe.z.abs() < 1e-6);
    assert_eq!(calls[0].2, at(8.0, 0.0));
}

#[test]
fn strict_starts_do_not_probe_and_long_range_uses_the_first_foreign_cell() {
    let map = Map {
        terrain: Terrain::LongRange,
        target: Some(0),
        ..Map::default()
    };
    let mut cache = PortalCheckCache::new(Some(PlanParams {
        path_type: 0x4104,
        router: 7,
    }));
    let goals = [goal(151.0, 1.0)];
    let mut q = request(&goals);
    q.strict = true;
    assert_eq!(run(&map, &mut cache, q).unwrap().status, 1);
    assert_eq!(map.probes.get(), 1);
    q.strict = false;
    assert_eq!(run(&map, &mut cache, q).unwrap().status, 0);
    assert_eq!(map.calls.borrow()[0].1[0].probe, at(0.0, 128.0));
    cache.params = None;
    assert_eq!(run(&map, &mut cache, q).unwrap().status, 1);
}

#[test]
fn maximum_open_weight_respects_area_and_retains_goal_indices() {
    let map = Map {
        target: Some(2),
        ..Map::default()
    };
    let goals = [goal(-1.0, 9.0), goal(4.0, 3.0), goal(5.0, 3.0)];
    let mut q = request(&goals);
    q.weight = 10.0;
    let mut cache = PortalCheckCache::default();
    assert_eq!(run(&map, &mut cache, q).unwrap().index, 2);
    q.any_area = true;
    run(&map, &mut cache, q).unwrap();
    q.weight = 9.0;
    run(&map, &mut cache, q).unwrap();
    let calls = map.calls.borrow();
    assert_eq!((calls[0].2, calls[0].3, calls[0].4), (at(4.0, 0.0), 3.0, 3));
    assert_eq!((calls[1].2, calls[1].3), (at(-1.0, 0.0), 9.0));
    assert_eq!(calls[2].2, at(8.0, 0.0));
}

#[test]
fn failure_codes_separate_absent_cell_tree_goals_and_path() {
    for (terrain, x, expected) in [
        (Terrain::Closed, 4.0, 1),
        (Terrain::NoTree, 4.0, 2),
        (Terrain::Open, -1.0, 4),
        (Terrain::Open, 4.0, 5),
    ] {
        let map = Map {
            terrain,
            ..Map::default()
        };
        let mut cache = PortalCheckCache::default();
        assert_eq!(
            run(&map, &mut cache, request(&[goal(x, 2.0)]))
                .unwrap()
                .status,
            expected
        );
        if expected == 1 {
            assert_eq!(map.probes.get(), 65);
        }
    }
}

#[test]
fn retry_detaches_the_first_start_and_restores_all_flags_on_error() {
    for fail in [false, true] {
        let map = Map {
            terrain: Terrain::Retry,
            target: Some(0),
            fail,
            ..Map::default()
        };
        let mut cache = PortalCheckCache::default();
        cache.flags = 0x30;
        let result = run(&map, &mut cache, request(&[goal(4.0, 2.0)]));
        if fail {
            assert_eq!(result, Err(Unsupported));
        } else {
            assert_eq!(result.unwrap().status, 0);
        }
        let calls = map.calls.borrow();
        assert_eq!(calls.len(), 2);
        assert_eq!((calls[0].0, calls[1].0), (0x30, RELAXED | 0x30));
        assert_eq!(calls[1].1.len(), 1);
        assert_eq!(calls[1].1[0].point, calls[0].1[0].point);
        assert_ne!(calls[1].1[0].probe, calls[0].1[0].probe);
        assert_eq!(cache.flags, 0x30);
    }
}

#[test]
fn portal_legs_keep_the_start_area_but_accept_the_other_end() {
    let lot = LotConnectivity::default();
    let mut cache = PortalCheckCache::new(Some(PlanParams {
        path_type: 0x4200,
        router: 0,
    }));
    cache.flags = 15;
    let map = Map {
        terrain: Terrain::LongRange,
        target: Some(0),
        ..Map::default()
    };
    let start = at(0.0, 0.0);
    let end = at(-1.0, 1.0);
    assert_eq!(leg(&map, &lot, &mut cache, start, end).unwrap().status, 1);
    let map = Map {
        terrain: Terrain::Rings,
        ..map
    };
    let outcome = leg(&map, &lot, &mut cache, start, end).unwrap();
    assert_eq!(outcome.status, 0);
    assert_eq!(outcome.cells.len(), 1);
    let calls = map.calls.borrow();
    assert_eq!(calls[0].1[0].probe.x, 0.5);
    assert_eq!((calls[0].2, calls[0].3, calls[0].4), (end, 1.0, 1));
}

#[test]
fn access_updates_only_the_saved_tunnel_in_the_start_area() {
    let map = Map {
        blocked: true,
        ..Map::default()
    };
    let mut lot = LotConnectivity::default();
    lot.resize_areas(3);
    for (i, area) in lot.areas.iter_mut().enumerate().skip(1) {
        area.internal.push(Arc::new(PortalObject {
            number: i as u32,
            ends: [at(0.0, 0.0), at(4.0, 0.0)],
            ..PortalObject::default()
        }));
    }
    let mut cache = PortalCheckCache::default();
    let q = request(&[]);
    search(&map, &lot, &mut cache, q).unwrap();
    assert_eq!(cache.footprints.len(), 1);
    assert_eq!(
        (cache.footprints[0].id, cache.footprints[0].class),
        (0x1_1305, 8)
    );
    search(&Map::default(), &lot, &mut cache, q).unwrap();
    assert_eq!(cache.footprints.len(), 1);
    assert_eq!(cache.footprints[0].class, 0);
}

impl super::super::connectivity::ConnectivityWorld for Map {
    fn build_tunnels(&self, _: &mut LotConnectivity) -> Result<bool, Unsupported> {
        panic!("a current lot must not be rebuilt")
    }
    fn reset_cell_search(&self, _: bool) {}
    fn connected(
        &self,
        _: &mut PortalCheckCache,
        _: u64,
        _: &PortalGoal,
        records: &[PortalGoal],
    ) -> Result<Option<std::collections::BTreeSet<u32>>, Unsupported> {
        if self.fail {
            return Err(Unsupported);
        }
        Ok(Some(records.iter().map(|record| record.index).collect()))
    }
}

#[test]
fn graph_refreshes_intermediate_areas_and_propagates_a_failed_cell_query() {
    use super::super::portal_graph::SearchGraph;
    use std::collections::BTreeSet;
    let mut lot = LotConnectivity {
        tunnels_built: true,
        ..LotConnectivity::default()
    };
    lot.resize_areas(3);
    for i in 0..2 {
        let door = Arc::new(PortalObject {
            id: i + 1,
            sides: [i as u16, i as u16 + 1],
            ends: [at(i as f32, 0.0), at(i as f32 + 0.5, 0.0)],
            ..PortalObject::default()
        });
        for j in i..=i + 1 {
            let area = &mut lot.areas[j as usize];
            area.portals.push(Some(Arc::clone(&door)));
            area.links.push(Vec::new());
        }
    }
    for (fail, blocked, expected) in [
        (false, false, Ok(1)),
        (false, true, Ok(-1)),
        (true, false, Err(Unsupported)),
    ] {
        let mut cache = PortalCheckCache::default();
        let map = Map {
            fail,
            blocked,
            ..Map::default()
        };
        let graph = SearchGraph::new(&map, &lot, &mut cache);
        let mut found = BTreeSet::new();
        assert_eq!(
            graph.flood(0, &BTreeSet::from([2 << 16]), &mut found, 0),
            expected
        );
        assert_eq!(found.is_empty(), fail || blocked);
    }
}
