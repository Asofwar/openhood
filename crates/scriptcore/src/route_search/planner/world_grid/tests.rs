use super::*;
use super::{shore::Coast, water::WaterMap};
use crate::route_plan::Unsupported;
use oh_formats::{
    world_bounds,
    world_heightmap::WorldHeightmap,
    world_routing::{Graph, Node},
};

fn grid(width: u32, cells: Vec<[u8; 2]>) -> WorldGrid {
    let mut grid = WorldGrid {
        origin: [100.0, -50.0],
        width,
        height: cells.len() as u32 / width,
        cells,
        ..Default::default()
    };
    grid.prepare_layers();
    grid
}

#[test]
fn common_water_region_ignores_height_and_depth_but_requires_a_grid() {
    let outside = [180., 0., -30.];
    assert!(!WorldGrid::default().same_water_body(outside, outside));
    let grid = grid(3, vec![[7, 1], [7, 2], [0, 1], [127, 0], [127, 1], [8, 1]]);
    let from = [100., -20., -50.];
    assert!(grid.same_water_body(from, [104., 31., -50.]));
    assert!(!grid.same_water_body(from, [108., 0., -46.]));
    assert!(grid.same_water_body([108., 0., -50.], outside));
    assert!(grid.same_water_body([100., 0., -46.], [104., 0., -46.]));
    assert!(!grid.same_water_body([100., 0., -46.], outside));
}

#[test]
fn addresses_world_positions_before_testing_the_flat_index() {
    let grid = grid(
        3,
        vec![[1, 0], [0, 1], [0x7f, 3], [0x81, 2], [3, 8], [0, 0]],
    );
    assert_eq!(grid.center(4), [106.0, -44.0]);
    assert_eq!(grid.cell([106.0, -44.0]), 4);
    assert_eq!(grid.cell([99.5, -50.5]), 0);
    assert_eq!(grid.cell([99.0, -50.0]), 0x3fff_ffff);
    assert_eq!(grid.cell([103.99, -46.01]), 0);
    assert_eq!(grid.cell([104.0, -46.0]), 4);
    assert!(grid.contains([103.5, -50.0]));
    assert!(!grid.contains([104.0, -50.0]));
    assert!(!grid.contains([108.0, -50.0]));
    assert!(grid.contains([112.0, -50.0]));
    assert_eq!(grid.region(3), 0x81);
    assert_eq!(grid.flags(3), 2);
    assert!(!grid.contains([100.0, -42.0]));
    assert_eq!(grid.region(6), 0);
    assert_eq!(grid.flags(u32::MAX), 0);
}

#[test]
fn links_keep_vertex_order_and_apply_independent_selection_rules() {
    let mut grid = WorldGrid {
        shores: vec![
            Shore {
                key: 2,
                region: 6,
                shallow: 10,
                deep: NONE,
            },
            Shore {
                key: 2,
                region: 8,
                shallow: 11,
                deep: 20,
            },
            Shore {
                key: 2,
                region: 6,
                shallow: 12,
                deep: 21,
            },
            Shore {
                key: 3,
                region: 2,
                shallow: NONE,
                deep: 30,
            },
        ],
        ..Default::default()
    };
    assert_eq!(grid.shore_region(2, false), 6);
    assert_eq!(grid.shore_region(2, true), 0);
    assert_eq!(grid.shore_region(3, true), 2);
    assert_eq!(
        grid.region_shores(6).map(|s| s.shallow).collect::<Vec<_>>(),
        [10, 12]
    );
    assert_eq!(grid.shore_region(4, false), 0);
    assert_eq!(grid.link(2, 6, false, false, false), 10);
    assert_eq!(grid.link(2, 6, true, false, false), 21);
    assert_eq!(grid.link(2, 8, true, false, false), 20);
    assert_eq!(grid.link(2, 0, true, false, true), NONE);
    grid.blocked.insert(10);
    assert_eq!(grid.link(2, 6, false, false, false), 12);
    assert_eq!(grid.link(2, 6, false, false, true), 10);
    assert_eq!(grid.link(2, 8, true, true, false), 10);
    assert_eq!(grid.link(3, 0, false, true, false), 30);
    assert_eq!(grid.link(1, 6, false, true, true), NONE);
}

#[test]
fn overlapping_frames_count_cell_boundaries_and_release_them_separately() {
    let mut grid = grid(4, vec![[0, 0]; 12]);
    let frame = [103., -49., 104., -46.];
    let other = [104., -46., 111.5, -42.5];
    grid.block_bounds(frame);
    grid.block_bounds(other);
    let cells = |grid: &WorldGrid| {
        (0..12)
            .filter(|cell| grid.blocked.contains(cell))
            .collect::<Vec<_>>()
    };
    assert_eq!(cells(&grid), [0, 1, 4, 5, 6]);
    grid.clear_bounds(frame);
    assert_eq!(cells(&grid), [5, 6]);
    grid.clear_bounds(other);
    grid.clear_bounds(other);
    assert!(cells(&grid).is_empty());

    // A negative offset smaller than one cell truncates to zero.
    grid.block_bounds([98., -52., 101., -49.]);
    assert_eq!(cells(&grid), [0]);
}

#[test]
fn shoreline_counts_wrap_and_only_positive_signed_remainders_survive_removal() {
    let mut grid = grid(2, vec![[1, 0]; 2]);
    let frame = [101., -49., 102., -48.];
    for _ in 0..129 {
        grid.block_bounds(frame);
    }
    grid.clear_bounds(frame);
    assert!(!grid.blocked.contains(&0));
    for _ in 0..256 {
        grid.block_bounds(frame);
    }
    assert!(grid.blocked.contains(&0));
    grid.clear_bounds(frame);
    assert!(!grid.blocked.contains(&0));
}

#[test]
fn local_planner_sees_raw_pairs_and_the_first_disabled_layer() {
    let grid = grid(
        4,
        vec![
            [1, 1],
            [2, 2],
            [2, 4],
            [0, 0],
            [1, 8],
            [1, 16],
            [1, 6],
            [127, 0],
        ],
    );
    let view = grid.lot_grid();
    assert_eq!(view.cell_count, 8);
    assert_eq!((view.width, view.height), (4, 2));
    assert_eq!(view.regions[4..8], [2, 4, 0, 0]);
    assert_eq!(view.layers[0], [1, 1, 1, 0, 1, 1, 1, 0]);
    assert_eq!(view.layers[1], [1, 0, 1, 0, 1, 1, 0, 0]);
    assert_eq!(view.layers[2], [1, 0, 0, 0, 1, 1, 0, 0]);
    assert_eq!(view.layers[3], [1, 0, 0, 0, 0, 1, 0, 0]);
    assert_eq!(view.layers[4], [1, 0, 0, 0, 0, 0, 0, 0]);
}

#[test]
fn toggles_only_affected_classes_and_preserves_existing_costs() {
    let mut grid = grid(4, vec![[1, 0]; 8]);
    let outline = [[1.0, 1.0], [9.0, 1.0]];
    grid.mark_outline(5, 6, u64::MAX, &outline);
    grid.mark_outline(5, 7, 0x40 << 32, &outline[1..]);
    grid.mark_outline(5, 8, 0x40 << 32, &outline);
    assert_eq!(grid.lot_grid().classes[0], [1, 1, 1, 0, 0, 0, 0, 0]);
    assert_eq!(grid.lot_grid().classes[8], [1, 1, 1, 0, 0, 0, 0, 0]);
    assert_eq!(grid.lot_grid().classes[7], [0; 8]);
    grid.clear_outline(5, 8, 0x40 << 32);
    assert_eq!(grid.lot_grid().classes[8], [0, 0, 1, 0, 0, 0, 0, 0]);
    grid.clear_outline(5, 7, 0x40 << 32);
    assert_eq!(grid.lot_grid().classes[8], [0; 8]);
    assert_eq!(grid.lot_grid().classes[0], [1, 1, 1, 0, 0, 0, 0, 0]);
}

#[test]
fn vertical_lot_edges_do_not_move_sideways_or_lose_their_cost() {
    let mut grid = grid(4, vec![[1, 0]; 12]);
    grid.mark_boundary(&[[4., 9.], [4., 1.], [9., 1.], [9., 9.]]);
    let expected = [0, 1, 1, 0, 0, 1, 1, 0, 0, 1, 1, 0];
    grid.mark_outline(3, 2, u64::MAX, &[[4., 3.], [12., 3.]]);
    grid.clear_outline(3, 2, u64::MAX);
    for class in grid.lot_grid().classes {
        assert_eq!(class, &expected);
    }
}

fn heightmap(height: impl Fn(usize, usize) -> u16) -> WorldHeightmap {
    let mut bytes = Vec::new();
    for word in [17_u32, 17, 0.25_f32.to_bits(), 1.0_f32.to_bits(), 1] {
        bytes.extend(word.to_le_bytes());
    }
    for z in 0..17 {
        for x in 0..17 {
            bytes.extend(height(x, z).to_le_bytes());
        }
    }
    WorldHeightmap::parse(&bytes).unwrap()
}

fn mask_fixture(cells: [u8; 256]) -> world_bounds::WorldBounds {
    let mut bytes = vec![0, 3, 0xff, 0xa5];
    for word in [16_u32, 16, 16, 16, 1, 264, 1] {
        bytes.extend(word.to_le_bytes());
    }
    bytes.extend([0; 4]);
    bytes.extend(cells);
    world_bounds::parse(&bytes).unwrap()
}

#[test]
fn samples_every_metre_and_keeps_a_separating_column() {
    let mut mask = [0; 256];
    mask[3 * 16 + 3] = 0xff;
    mask[3 * 16 + 7] = 0x80;
    mask[3 * 16 + 11] = 0xff;
    let map = WaterMap {
        extents: [0., 0., 16., 16.],
        sea: 3.,
        bounds: &mask_fixture(mask),
        heights: &heightmap(|_, z| match z {
            0..=4 => 6, // exactly 1.5 m deep
            5..=8 => 9, // exactly 0.75 m
            9..=12 => 10,
            _ => 16, // dry land
        }),
    };
    let grid = map
        .scan(
            |p| p == [11.5, 3.5],
            |[x, _]| Ok(x < 4.),
            |p| Ok(p == [15.5, 3.5]),
        )
        .unwrap();
    assert_eq!((grid.width, grid.height), (5, 4));
    assert_eq!(grid.cells[0], [0, 0]);
    assert_eq!(grid.cells[1], [128, 0]);
    assert_eq!(grid.cells[2], [128, 1]);
    assert_eq!(grid.cells[3], [128, 28]);
    assert_eq!(grid.cells[5], [128, 28]);
    assert_eq!(grid.cells[10], [128, 30]);
    assert_eq!(grid.cells[15], [128, 0]);
    assert_eq!(grid.cells[16], [0, 0]);
    for row in grid.cells.chunks_exact(5) {
        assert_eq!(row[4], [0, 0]);
    }
}

#[test]
fn shore_normals_respect_the_lot_fallback_and_type_four_mask_cutoff() {
    let mut mask = [0; 256];
    mask[6 * 16 + 6] = 128;
    let map = WaterMap {
        extents: [0., 0., 16., 16.],
        sea: 3.,
        bounds: &mask_fixture(mask),
        heights: &heightmap(|_, _| 0),
    };
    assert_eq!(map.wading([5., 5.], 4, false, || Ok(0.71)), Ok(true));
    assert_eq!(map.wading([5., 5.], 4, false, || Ok(0.7)), Ok(false));
    assert_eq!(map.wading([6., 6.], 4, false, || Ok(1.)), Ok(false));
    assert_eq!(map.wading([6., 6.], 4, true, || Err(Unsupported)), Ok(true));
    assert_eq!(map.wading([6., 6.], 0, false, || Ok(1.)), Ok(true));
    assert_eq!(map.wading([0., 16.5], 4, false, || Ok(1.)), Ok(true));
    assert_eq!(
        map.wading([16., 0.], 4, false, || Err(Unsupported)),
        Ok(false)
    );
    assert_eq!(
        map.wading([16., 0.], 0, false, || Err(Unsupported)),
        Ok(true)
    );
    assert_eq!(
        map.wading([1., 1.], 0, false, || Err(Unsupported)),
        Err(Unsupported)
    );
}

#[test]
fn fails_closed_on_mismatched_world_data_and_unresolved_bridge_queries() {
    let mut map = WaterMap {
        extents: [0., 0., 16., 16.],
        sea: 3.,
        bounds: &mask_fixture([0; 256]),
        heights: &heightmap(|_, _| 0),
    };
    assert!(map
        .scan(|_| false, |_| Ok(false), |_| Err(Unsupported))
        .is_err());
    map.extents[2] = 32.;
    assert!(map.scan(|_| false, |_| Ok(false), |_| Ok(false)).is_err());
    map.extents[2] = f32::NAN;
    assert!(map.scan(|_| false, |_| Ok(false), |_| Ok(false)).is_err());
}

#[test]
fn widens_shoals_with_two_distinct_simultaneous_rings() {
    let mut grid = grid(9, vec![[128, 0]; 81]);
    grid.cells[40][1] = 30;
    grid.cells[68][0] = 0;
    grid.widen();
    assert_eq!(grid.flags(30), 28);
    assert_eq!(grid.flags(22), 16);
    assert_eq!(grid.flags(21), 16);
    assert_eq!(grid.flags(20), 0);
    assert_eq!(grid.flags(13), 0);
    assert_eq!(grid.flags(68), 0);
    assert_eq!(grid.flags(69), 28);
}

#[test]
fn overlap_checks_crossings_containment_strict_bounds_and_cyclic_matches() {
    let a = [[0., 0.], [0., 4.], [4., 4.], [4., 0.]];
    let b = [[-1., 1.], [-1., 2.], [6., 2.], [6., 1.]];
    let c = [[1., 2.], [1., 3.], [2., 2.]];
    let d = [[4., 1.], [4., 2.], [6., 2.]];
    let e = [[2., 2.], [2., 6.], [6., 2.]];
    let f = [[3., 6.], [6., 6.], [6., 3.]];
    let intersects =
        |x: &[[f32; 2]], y: &[[f32; 2]]| overlap(x, bounds(x).unwrap(), y, bounds(y).unwrap());
    assert_eq!(bounds(&[]), None);
    assert_eq!(bounds(&b), Some([-1., 1., 6., 2.]));
    assert!(intersects(&a, &b));
    assert!(intersects(&a, &c));
    assert!(intersects(&c, &a));
    assert!(!intersects(&a, &d));
    assert!(!intersects(&e, &f));
    let first = [[0., 0.], [2., 2.]];
    let near = [[2., 2.005], [0., 0.005]];
    let far = [[2., 2.02], [0., 0.02]];
    assert!(intersects(&first, &near));
    assert!(!intersects(&first, &far));
}

#[test]
fn a_world_outline_checks_squares_from_the_scaled_clipped_minimum() {
    let mut grid = grid(8, vec![[128, 2]; 32]);
    let extent = [0., 0., 28., 16.];
    grid.cells[3] = [1, 0];
    let outline = [[10.5, 5.], [10.5, 6.], [11.75, 6.], [11.75, 5.]];
    grid.exclude(extent, &outline);
    let closed: Vec<_> = grid
        .cells
        .iter()
        .enumerate()
        .filter_map(|(i, &cell)| (cell == [0, 2]).then_some(i))
        .collect();
    assert_eq!(closed, [2, 10, 11]);
    assert_eq!(grid.cells[3], [1, 0]);
    let before = grid.cells.clone();
    grid.exclude(extent, &[[-4., 0.], [-4., 16.], [0., 16.]]);
    grid.exclude(extent, &[[0., 0.], [0., 4.], [101., 4.], [101., 0.]]);
    grid.exclude(extent, &[]);
    assert_eq!(grid.cells, before);
}

#[test]
fn numbers_horizontal_runs_and_recycles_the_first_smallest_region() {
    let mut grid = grid(
        6,
        vec![
            [128, 0],
            [128, 0],
            [0, 0],
            [128, 0],
            [128, 0],
            [0, 0],
            [0, 0],
            [128, 0],
            [0, 0],
            [0, 0],
            [128, 0],
            [0, 0],
            [128, 0],
            [128, 0],
            [0, 0],
            [0, 0],
            [128, 0],
            [0, 0],
        ],
    );
    grid.label_regions();
    assert_eq!(grid.region(0), 1);
    assert_eq!(grid.region(12), 1);
    // The seed skips the first cell after the separator.
    assert_eq!(grid.region(3), 128);
    assert_eq!(grid.region(4), 2);
    assert_eq!(grid.region(16), 2);
    assert_eq!(grid.region_size(0), 0);
    assert_eq!(grid.region_size(1), 5);
    assert_eq!(grid.region_size(2), 3);
    assert_eq!(grid.region_size(127), 0);
    assert_eq!(grid.region_size(128), 0);
    assert_eq!(grid.region(5), 0);
    let mut islands = WorldGrid {
        width: 381,
        height: 1,
        cells: [[128, 1], [0, 0], [0, 0]].repeat(127),
        ..Default::default()
    };
    islands.label_regions();
    assert_eq!(islands.cells[0], [0, 1]);
    assert_eq!(islands.region(3), 2);
    assert_eq!(islands.region(378), 1);
    assert_eq!(islands.region_size(1), 1);
    assert_eq!(islands.region_size(127), 1);
}

fn shoreline_graph() -> Graph {
    let node = |usage| Node {
        tile: [1, 0],
        point: [80, 80],
        usage,
        edges: Vec::new(),
    };
    Graph {
        dimensions: [2, 1],
        nodes: vec![node(5), node(0x4113), node(0x802)],
    }
}

#[test]
fn joins_water_to_land_in_vertex_order_and_keeps_the_usage_bank() {
    let mut grid = grid(17, vec![[0, 0]; 85]);
    grid.origin = [0., 0.];
    let mut graph = shoreline_graph();
    // The vertex at (42, 10) is in cell 44 on a 17-column grid.
    grid.cells[27] = [1, 2];
    grid.cells[10] = [1, 0];
    grid.cells[45] = [2, 0];
    let source = Coast {
        sea: 2.,
        on_lot: &|_| false,
        ground: &|p| Ok(if p[1] < 10. { 0. } else { 1. }),
        pond: &|_| Ok(false),
        can_wade: &|_| Ok(true),
    };
    let changes = grid
        .connect(&graph, &source, |i| Ok([1, i as u16]))
        .unwrap();
    assert_eq!(changes, [(2, 0x815)]);
    for (index, usage) in changes {
        graph.nodes[index].usage = usage;
    }
    assert_eq!(graph.nodes[0].usage, 5);
    assert_eq!(graph.nodes[1].usage, 0x4113);
    assert_eq!(graph.nodes[2].usage, 0x815);
    assert_eq!(grid.region(44), 127);
    assert!(!grid.contains([42., 10.]));
    assert_eq!(grid.shore_region(0x1_0001, false), 0);
    assert_eq!(grid.shore_region(0x1_0001, true), 1);
    assert_eq!(grid.link(0x1_0001, 1, true, false, false), 10);
    assert_eq!(grid.link(0x1_0001, 2, false, false, false), 45);
    assert_eq!(grid.link(0x1_0001, 1, false, false, false), NONE);
}

#[test]
fn a_water_vertex_of_kind_two_checks_nearby_points_and_lot_boundaries() {
    let mut graph = shoreline_graph();
    let mut grid = grid(17, vec![[0, 0]; 85]);
    grid.origin = [0., 0.];
    grid.cells[44] = [3, 0];
    grid.cells[45] = [3, 0];
    grid.cells[43] = [3, 0];
    let source = Coast {
        sea: 2.,
        on_lot: &|p| p == [38., 10.],
        ground: &|p| Ok(if (p[0] - 42.).abs() < 0.5 { 1. } else { 2. }),
        pond: &|_| Ok(false),
        can_wade: &|_| Ok(true),
    };
    let changes = grid
        .connect(&graph, &source, |i| Ok([1, i as u16]))
        .unwrap();
    assert_eq!(changes, [(1, 0x4110), (2, 0x815)]);
    for (index, usage) in changes {
        graph.nodes[index].usage = usage;
    }
    assert_eq!(graph.nodes[1].usage, 0x4110);
    assert_eq!(graph.nodes[2].usage, 0x815);
    assert_eq!(grid.link(0x1_0002, 3, false, false, false), 45);
    assert_eq!(grid.region(44), 3);
}

#[cfg(native_stubs)]
#[test]
fn publishes_from_saved_sources_only_after_successful_preparation() -> anyhow::Result<()> {
    use crate::{
        route_search::world::SavedSearchWorld, saved_world_routing::routing_fixture,
        world_name::WorldIdentity,
    };
    use oh_dbpf::{Package, PackageWriter, Tgi};
    use oh_world::native_objects::NativeObjects;

    // A world with no object layers and a gently sloping floor, entirely
    // above sea level in the right half of the map.
    let mut writer = PackageWriter::new();
    writer.add(
        Tgi {
            type_id: 0x9062_0000,
            group: 1,
            instance: 1,
        },
        &[2, 0, 0, 0, 0, 0, 0, 0],
        false,
    )?;
    let package = Package::from_bytes(writer.finish()?)?;
    let objects = NativeObjects::from_saved([])?;
    let mut routing = routing_fixture(0, false);
    routing.extents = Some([0., 0., 16., 16.]);
    routing.sea_level = Some(2.);
    let prepared = {
        let mut world =
            SavedSearchWorld::new(&objects, &package, [], routing.sea_level, &|_, _| None).unwrap();
        assert!(WorldGrid::build(&world, WorldIdentity::UNDEFINED).is_err());
        world.routing = Some(&routing);
        WorldGrid::build(&world, WorldIdentity::UNDEFINED)?
    };
    assert!(routing.grid.cells.is_empty());
    prepared.publish(&mut routing);
    let grid = &routing.grid;
    assert_eq!([grid.width, grid.height], [5, 4]);
    assert_eq!(grid.region_size(1), 8);
    assert!(grid.contains([5., 7.]));
    assert!(!grid.contains([10., 7.]));
    assert_eq!(grid.lot_grid().layers[0][..5], [1, 1, 0, 0, 0]);
    assert!(grid.shores.is_empty());
    Ok(())
}

/// The original closes three places of Egypt by its own numbers. The first is
/// smaller than two cells.
#[test]
fn egypt_closes_the_water_of_three_places() {
    let extent = [0., 0., 2048., 2048.];
    let closed = |name| {
        let mut grid = grid(513, vec![[128, 0]; 513 * 512]);
        grid.exclude_places(name, extent);
        let points = [
            [670., 1015.],
            [1870., 1190.],
            [1910., 1165.],
            [1890., 1150.],
            [700., 1015.],
        ];
        points.map(|[x, z]: [f32; 2]| {
            let cell = (z / 4.) as usize * 513 + (x / 4.) as usize;
            grid.cells[cell][0] == 0
        })
    };
    assert_eq!(closed(0x0859_db48), [true, true, true, false, false]);
    assert_eq!(closed(0x0859_db4c), [false; 5]);
}
