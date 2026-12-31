pub(crate) mod changes;
mod filters;
mod package;

use super::{extent, flood, LotGeometry};
use crate::route_plan::Unsupported;
use crate::route_search::planner::connectivity::PortalGoal;
use crate::route_search::{
    planner::{
        point_check,
        portal_search::NodePoint,
        portal_state::{PlanParams, PortalCheckCache},
        quadtree::{CellWorld, SearchCells},
    },
    world_portals::LotPortals,
    world_space::{point_class, point_open},
};

/// A complete version 10 lot with one routing floor. Its saved bounds
/// [0.5, 0.5, 5.5, 3.5] produce an 8 m square and an 8 by 6 m search area.
#[derive(Default)]
pub(crate) struct Fixture {
    shapes: Vec<u8>,
    count: u32,
    entries: Vec<(u32, u32)>,
    nodes: Vec<u8>,
    node_count: u32,
    floor: Option<i32>,
    /// The owner of the shapes added next, instead of a fresh one.
    pub(crate) owner: Option<u32>,
}

fn words(bytes: &mut Vec<u8>, values: impl IntoIterator<Item = u32>) {
    bytes.extend(values.into_iter().flat_map(u32::to_le_bytes));
}

impl Fixture {
    pub(crate) fn on_floor(floor: i32) -> Self {
        Self {
            floor: Some(floor),
            ..Self::default()
        }
    }

    fn shape_header(&mut self, kind: u32, category: i8, class: i8, cost: f32) {
        self.count += 1;
        let flags = u32::from_le_bytes([class as u8, category as u8, 0, 0]);
        let body = &mut self.shapes;
        words(
            body,
            [
                self.count,
                kind,
                73,
                0,
                self.owner.unwrap_or(100 + self.count),
                0,
                cost.to_bits(),
                0,
                0,
                flags,
            ],
        );
    }

    /// An object shape with one outline in each of its groups.
    pub(crate) fn object_shape(&mut self, category: i8, groups: &[&[[f32; 2]]]) -> u32 {
        let index = self.outlines(4, category, groups);
        self.shapes.extend([0, 0]);
        index
    }

    pub(crate) fn outlined_shape(&mut self, category: i8, vertices: &[[f32; 2]]) -> u32 {
        self.outlines(3, category, &[vertices])
    }

    fn outlines(&mut self, kind: u32, category: i8, groups: &[&[[f32; 2]]]) -> u32 {
        use crate::route_search::planner::world_grid::bounds;

        self.shape_header(kind, category, 3, 1.0);
        let body = &mut self.shapes;
        words(body, [groups.len() as u32]);
        for vertices in groups {
            words(body, [1, vertices.len() as u32]);
            words(body, vertices.iter().flatten().copied().map(f32::to_bits));
            words(body, bounds(vertices).unwrap().map(f32::to_bits));
            body.push(1);
        }
        self.entry(self.count, 0)
    }

    pub(crate) fn shape(
        &mut self,
        kind: u32,
        category: i8,
        class: i8,
        cost: f32,
        part: u32,
    ) -> u32 {
        self.shape_header(kind, category, class, cost);
        let body = &mut self.shapes;
        if kind == 7 {
            words(body, [0, 0, 6.0_f32.to_bits(), 4.0_f32.to_bits()]);
        } else {
            words(body, [0]);
            match kind {
                4 | 5 => body.extend([0, 0]),
                9 => body.push(0),
                11 => body.extend(99_u64.to_le_bytes()),
                _ => (),
            }
        }
        self.entry(self.count, part)
    }

    pub(crate) fn entry(&mut self, id: u32, part: u32) -> u32 {
        let index = self.entries.len() as u32;
        self.entries.push((id, part));
        index
    }

    pub(crate) fn proxy(&mut self, target: u32, permissions: u64, inherit: bool) -> u32 {
        self.count += 1;
        words(
            &mut self.shapes,
            [self.count, 1, target, 0.125_f32.to_bits()],
        );
        self.shapes.extend(permissions.to_le_bytes());
        self.shapes.push(inherit as u8);
        self.entry(self.count, 0)
    }

    pub(crate) fn geometry(&self) -> LotGeometry {
        self.lot().geometry.unwrap()
    }

    pub(crate) fn branch(&mut self, quarters: u32) {
        self.node_count += 1;
        words(&mut self.nodes, [1 | quarters << 24]);
    }

    pub(crate) fn leaf(&mut self, header: u32, masks: &[(u32, u64)]) {
        self.node_count += 1;
        words(&mut self.nodes, [header | (masks.len() as u32) << 24]);
        for &(index, mask) in masks {
            words(&mut self.nodes, [index]);
            self.nodes.extend(mask.to_le_bytes());
        }
    }

    pub(crate) fn bytes(&self) -> Vec<u8> {
        let mut bytes = vec![0; 16 + 251];
        let mut put = |at: usize, word: u32| bytes[at..at + 4].copy_from_slice(&word.to_le_bytes());
        for (at, word) in [
            (0, 5),
            (4, 2),
            (8, 10),
            (12, 251),
            (16, 8),
            (20, 73),
            (56, 1),
            (187, 7),
        ] {
            put(at, word);
        }
        for base in [59, 123] {
            for index in [0, 5, 10, 15] {
                put(base + index * 4, 1.0_f32.to_bits());
            }
        }
        for (index, value) in [0.5_f32, 0.5, 5.5, 3.5].into_iter().enumerate() {
            put(223 + index * 4, value.to_bits());
        }
        words(&mut bytes, [10, 0]);
        let mut levels = Vec::new();
        words(
            &mut levels,
            [
                1,
                self.floor.unwrap_or(-1) as u32,
                1,
                1.5_f32.to_bits(),
                12,
                self.entries.len() as u32,
            ],
        );
        for &(id, part) in &self.entries {
            words(&mut levels, [id, part]);
        }
        words(&mut levels, [self.node_count]);
        levels.extend(&self.nodes);
        words(
            &mut bytes,
            [4 + levels.len() as u32, 8 + self.shapes.len() as u32],
        );
        bytes.extend(levels);
        words(&mut bytes, [10, self.count]);
        bytes.extend(&self.shapes);
        words(&mut bytes, [1, 0]);
        bytes
    }

    pub(crate) fn lot(&self) -> LotPortals {
        LotPortals::read(&self.bytes(), false).unwrap()
    }
}

#[test]
fn clips_endpoints_to_the_signed_floor_and_half_open_padded_bounds() {
    let lot = Fixture::default().lot();
    assert_eq!(point_class(&lot, 0.0, 0.0, 0), Ok(None));
    assert_eq!(point_class(&lot, -1.0, -1.0, -1), Ok(Some(12)));
    assert_eq!(point_class(&lot, 6.999, 4.999, -1), Ok(Some(12)));
    for (x, z) in [(-1.001, 0.0), (7.0, 1.0), (1.0, 5.0), (f32::NAN, 0.0)] {
        assert_eq!(point_class(&lot, x, z, -1), Ok(None));
    }
    assert!(!point_open(&lot, 0.0, 0.0, -1).unwrap());
    assert_eq!(
        point_class(&LotPortals::default(), 0.0, 0.0, 0),
        Err(Unsupported)
    );
}

#[test]
fn chooses_quadrants_and_uses_the_floor_default_for_missing_children() {
    let mut f = Fixture::default();
    let a = f.shape(3, 1, 1, 1.0, 0);
    let b = f.shape(3, 1, 13, 1.0, 0);
    f.branch(0b1001);
    f.branch(0b0100);
    f.leaf(8, &[(a, 0)]);
    f.leaf(8, &[(b, u64::MAX)]);
    let lot = f.lot();
    assert_eq!(point_class(&lot, 0.99, 1.0, -1), Ok(Some(12)));
    assert_eq!(point_class(&lot, 1.0, 0.99, -1), Ok(Some(1)));
    assert_eq!(point_class(&lot, 3.0, 2.99, -1), Ok(Some(12)));
    assert_eq!(point_class(&lot, 3.0, 3.0, -1), Ok(Some(13)));
    assert!(point_open(&lot, 3.0, 3.0, -1).unwrap());
}

#[test]
fn the_tree_starts_a_whole_leaf_outside_the_saved_bounds() {
    // Placement bounds are half a metre outside the nominal lot.
    for (bounds, max, side) in [
        ([-0.5, -0.5, 64.5, 64.5], [66.0, 66.0], 128.0),
        ([-0.5, -0.5, 20.5, 30.5], [22.0, 32.0], 64.0),
        ([-0.5, -0.5, 20.5, 25.5], [22.0, 27.0], 32.0),
        // An extent that already is a power of two is its own root.
        ([-0.5, -0.5, 60.5, 40.5], [62.0, 42.0], 64.0),
    ] {
        assert_eq!(extent(bounds), Some(([[-2.0, -2.0], max], side)));
    }
}

#[test]
fn selects_mask_bits_in_x_fastest_order_in_both_halves() {
    let mut f = Fixture::default();
    let obstacle = f.shape(3, 1, 8, 1.0, 0);
    let floor = f.shape(7, 0, 12, 1.0, 0);
    let mask = 1 | 1 << 7 | 1 << 17 | 1 << 32 | 1 << 39;
    f.leaf(0, &[(obstacle, mask), (floor, u64::MAX)]);
    let lot = f.lot();
    for (x, z) in [
        (-0.5, -0.5),
        (6.5, -0.5),
        (0.5, 1.5),
        (-0.5, 3.5),
        (6.5, 3.5),
    ] {
        assert_eq!(point_class(&lot, x, z, -1), Ok(Some(8)));
    }
    for (x, z) in [(-0.5, 0.5), (1.5, 0.5), (1.5, 1.5), (0.5, 3.5), (6.5, 4.5)] {
        assert_eq!(point_class(&lot, x, z, -1), Ok(Some(0)));
    }
}

pub(crate) fn at(x: f32, z: f32) -> NodePoint {
    NodePoint { x, z, level: -1 }
}

#[test]
fn obstacles_preserve_mask_order_and_repetitions() {
    let mut f = Fixture::default();
    let a = f.shape(3, 1, 5, 1.0, 0);
    let b = f.shape(4, 12, 0, 1.0, 2);
    f.leaf(0, &[(b, 1 << 32), (a, 1), (a, 1 << 32), (b, 1 << 32)]);
    let g = f.geometry();
    let cache = PortalCheckCache::default();
    let cell = g.cell(at(-0.5, 3.5), &cache).unwrap().unwrap();
    assert_eq!(
        g.obstacles(cell, &cache).unwrap(),
        [(12, 102, 73), (1, 101, 73), (12, 102, 73)]
    );
}

#[test]
fn connectivity_uses_record_positions_and_skips_closed_starts() {
    let mut f = Fixture::default();
    let floor = f.shape(7, 10, 0, 1.0, 0);
    f.leaf(0, &[(floor, 0b1011)]);
    let g = f.geometry();
    let cache = PortalCheckCache::default();
    let goals = [1.5, 0.5, 2.5, -0.5, -1.5].map(|x| PortalGoal {
        point: at(x, -0.5),
        index: 44,
        ..PortalGoal::default()
    });
    assert_eq!(
        g.connected(&cache, &goals[3], &goals),
        Ok(Some([1, 3].into()))
    );
    assert_eq!(g.connected(&cache, &goals[0], &goals), Ok(None));
    assert_eq!(g.connected(&cache, &goals[3], &goals[..1]), Ok(None));
}

#[test]
fn one_flood_classifies_a_square_once_and_as_a_single_lookup_does() {
    let mut f = Fixture::default();
    let floor = f.shape(7, 10, 0, 1.0, 0);
    let wall = f.shape(3, 1, 8, 2.0, 0);
    f.leaf(0, &[(floor, 0b1011), (wall, 1 << 9)]);
    let g = f.geometry();
    let mut cache = PortalCheckCache::default();
    for flags in [0, 0x11_0000, 0x20, 0x20_002f] {
        cache.flags = flags;
        let mut cells = flood::FloodCells::new(&g, &cache);
        let mut squares = std::collections::HashSet::new();
        for step in 0..32 * 32 {
            let point = at(
                (step % 32) as f32 * 0.25 - 0.9,
                (step / 32) as f32 * 0.25 - 0.9,
            );
            let single = g.tree_cell(point, &cache).unwrap().unwrap();
            for clip in [false, true] {
                let number = cells.lookup(point, clip).unwrap();
                let cell = number.map(|number| cells.cell(number));
                let world = [CellWorld::tree_cell, CellWorld::cell][usize::from(clip)];
                assert_eq!(Ok(cell), world(&g, point, &cache));
            }
            squares.insert([single.x, single.z, single.size].map(f32::to_bits));
        }
        assert!(squares.len() > 1 && squares.len() < 32 * 32);
        assert_eq!(cells.classified(), squares.len());
        assert_eq!(cells.find(at(-9., 0.)), Ok(None));
    }
}

#[test]
fn whole_quarter_and_sixteenth_use_the_correct_bit_and_bounds() {
    let mut f = Fixture::default();
    let a = f.shape(3, 1, 1, 4.0, 0);
    let b = f.shape(3, 1, 8, 2.0, 0);
    f.leaf((1 << 5) | (1 << 13), &[(a, 1 << 4), (b, 1 << 18)]);
    let g = f.geometry();
    let cache = PortalCheckCache::new(None);
    assert_eq!(g.root(-1), Some([-1.0, -1.0, 8.0]));
    assert_eq!(g.root(0), None);
    let q = g.cell(at(6.0, 1.0), &cache).unwrap().unwrap();
    assert_eq!((q.x, q.z, q.size, q.class, q.cost), (5.0, 1.0, 4.0, 1, 4.0));
    let s = g.cell(at(2.0, 2.0), &cache).unwrap().unwrap();
    assert_eq!(
        (s.x, s.z, s.size, s.class, s.cost),
        (2.0, 2.0, 2.0, 8, f32::MAX)
    );
    let top = g.tree_cell(at(6.5, 6.5), &cache).unwrap().unwrap();
    assert_eq!((top.x, top.z, top.size, top.class), (6.5, 6.5, 1.0, 12));
    assert_eq!(g.cell(at(6.5, 6.5), &cache), Ok(None));
}

#[test]
fn proxy_permissions_target_and_owning_router_have_distinct_effects() {
    let mut f = Fixture::default();
    f.shape(3, 1, 7, 2.0, 0);
    let a = f.proxy(1, 4, true);
    let b = f.proxy(1, u64::MAX, false);
    let c = f.proxy(1, u64::MAX, true);
    f.leaf(0, &[(a, 1), (b, 2), (c, 4)]);
    let lot = f.lot();
    assert_eq!(point_class(&lot, -0.5, -0.5, -1), Ok(Some(12)));
    assert_eq!(point_class(&lot, 0.5, -0.5, -1), Ok(Some(0)));
    assert_eq!(point_class(&lot, 1.5, -0.5, -1), Ok(Some(7)));
    let g = lot.geometry.unwrap();
    let mut cache = PortalCheckCache::new(Some(PlanParams {
        path_type: 0x104,
        router: 55,
    }));
    assert_eq!(g.cell(at(-0.5, -0.5), &cache).unwrap().unwrap().class, 7);
    assert_eq!(g.cell(at(0.5, -0.5), &cache).unwrap().unwrap().cost, 50.0);
    cache.params.as_mut().unwrap().router = 101;
    assert_eq!(g.cell(at(-0.5, -0.5), &cache).unwrap().unwrap().class, 12);
}

#[test]
fn all_serialized_kinds_select_their_own_rules() {
    for (kind, part, expected) in [
        (2, 0, 6),
        (3, 0, 6),
        (4, 0, 8),
        (4, 1, 6),
        (4, 2, 8),
        (4, 3, 0),
        (5, 0, 6),
        (6, 0, 6),
        (7, 0, 0),
        (8, 0, 6),
        (9, 0, 6),
        (10, 0, 6),
        (11, 0, 0),
    ] {
        let mut f = Fixture::default();
        let entry = f.shape(kind, 9, 6, 4.0, part);
        f.leaf(8, &[(entry, u64::MAX)]);
        let lot = f.lot();
        assert_eq!(
            point_class(&lot, 1.0, 1.0, -1),
            Ok(Some(expected)),
            "kind {kind} part {part}"
        );
    }
}

#[test]
fn overlay_order_and_representative_bit_control_special_metadata() {
    let mut f = Fixture::default();
    let a = f.shape(3, 1, 6, 2.0, 0x400);
    let b = f.shape(3, 1, 1, 1.0, 0x800);
    let c = f.shape(3, 1, 9, 2.0, 0);
    f.leaf(0, &[(a, 3), (b, 2), (c, 2)]);
    let lot = f.lot();
    assert_eq!(point_class(&lot, -0.5, -0.5, -1), Ok(Some(12)));
    assert_eq!(point_class(&lot, 0.5, -0.5, -1), Ok(Some(1)));
    f.nodes.clear();
    f.node_count = 0;
    f.leaf(8, &[(a, 3), (b, 2), (c, 2)]);
    assert_eq!(point_class(&f.lot(), 0.5, -0.5, -1), Ok(Some(9)));
}

#[test]
fn category_twenty_two_takes_precedence_and_marker_preserves_class_two() {
    let mut f = Fixture::default();
    let high = f.shape(3, 10, 10, 1.0, 0);
    let low = f.shape(3, 22, 2, 1.0, 0);
    let keep = f.shape(3, 31, 12, 1.0, 0);
    let dynamic = f.shape(3, 20, 8, 2.0, 0);
    f.leaf(0, &[(high, 7), (low, 3), (keep, 1), (dynamic, 8)]);
    let lot = f.lot();
    for (x, want) in [(-0.5, 2), (0.5, 0), (1.5, 10), (2.5, 1)] {
        assert_eq!(point_class(&lot, x, -0.5, -1), Ok(Some(want)));
    }
    let g = lot.geometry.unwrap();
    assert_eq!(
        g.cell(at(2.5, -0.5), &PortalCheckCache::default())
            .unwrap()
            .unwrap()
            .cost,
        100_000.0
    );
}

#[test]
fn point_check_keeps_parameters_but_resets_penetration_flags() {
    let mut f = Fixture::default();
    let a = f.shape(4, 9, 1, 3.0, 0);
    let b = f.shape(3, 12, 4, 1.0, 0);
    let floor = f.shape(7, 10, 0, 1.0, 0);
    f.leaf(0, &[(a, 1), (b, 2), (floor, u64::MAX)]);
    let lot = f.lot();
    let g = lot.geometry.as_ref().unwrap();
    let mut cache = PortalCheckCache::new(Some(PlanParams {
        path_type: 0x104,
        router: 55,
    }));
    cache.flags = 0x24;
    let crossed = g.cell(at(-0.5, -0.5), &cache).unwrap().unwrap();
    assert_eq!((crossed.class, crossed.cost), (13, 3.0));
    assert!(!point_check::point_open(&lot, &cache, 73, at(-0.5, -0.5)).unwrap());
    cache.ignored.push(101);
    assert!(point_check::point_open(&lot, &cache, 73, at(-0.5, -0.5)).unwrap());
    assert!(!point_check::point_open(&lot, &cache, 74, at(-0.5, -0.5)).unwrap());
    cache.ignored.clear();
    cache.params.as_mut().unwrap().router = 101;
    assert!(point_check::point_open(&lot, &cache, 73, at(-0.5, -0.5)).unwrap());
}
