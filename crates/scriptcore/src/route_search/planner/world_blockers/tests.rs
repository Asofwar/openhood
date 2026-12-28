use super::*;

fn square(x: f32, z: f32, size: f32) -> Vec<Point> {
    vec![[x, z], [x + size, z], [x + size, z + size], [x, z + size]]
}

fn example() -> Blocker {
    Blocker {
        key: 17,
        source: 17,
        lot: 5,
        mask: u64::MAX,
        owner_kind: ShapeOwner::Object,
        selector: 1,
        subject: 0,
        contours: vec![square(254.0, 20.0, 4.0)],
        bounds: [254.0, 20.0, 258.0, 24.0],
    }
}

fn registry(entry: Blocker) -> WorldBlockers {
    let mut world = WorldBlockers::new([0., 0., 512., 512.]).unwrap();
    world.insert(entry);
    world
}

fn unknown(_: Point) -> Result<bool, Unsupported> {
    Err(Unsupported)
}

#[test]
fn half_open_bounds_and_unpadded_containment() {
    let world = registry(example());
    let check = |p| world.point_blocked(p, &[], 7, 0, unknown).unwrap();
    assert!(check([254., 20.]));
    assert!(check([256., 22.]));
    assert!(!check([258., 22.]));
    assert!(!check([256., 24.]));
    assert!(!check([253.9999, 22.]));
    assert!(!check([256., 19.9999]));
    assert_eq!(world.outlines().count(), 2);
}

#[test]
fn segment_crosses_closing_edge_or_contains_an_endpoint() {
    let world = registry(example());
    let check = |a, b| {
        world
            .segment_blocked(a, b, &PlanParams::default(), false, &[], unknown)
            .unwrap()
    };
    assert!(check([240., 21.], [400., 21.]));
    assert!(check([400., 21.], [240., 21.]));
    assert!(check([250., 22.], [254., 22.]));
    assert!(check([257., 21.], [257., 21.]));
    assert!(!check([258., 21.], [258., 21.]));
    assert!(!check([240., 20.], [300., 40.]));
    assert!(contour::crosses(&square(0., 0., 4.), [-2., 2.], [2., 2.]));
}

#[test]
fn parallel_tolerance_is_absolute_and_edge_ends_count() {
    let vertical = [[0., 0.], [0., 1.]];
    assert!(contour::crosses(&vertical, [-0.005, 0.], [0.005, 0.]));
    assert!(!contour::crosses(&vertical, [-0.004, 0.], [0.004, 0.]));
    assert!(!contour::crosses(&vertical, [0., -1.], [0., 2.]));
}

#[test]
fn owner_subject_permissions_and_water_are_independent_filters() {
    let point = [255., 21.];
    let world = registry(Blocker {
        key: !17,
        mask: 5,
        subject: 9,
        owner_kind: ShapeOwner::Sim,
        ..example()
    });
    let check = |follower, path_type, ignored: &[u64]| {
        world
            .point_blocked(point, ignored, follower, path_type, unknown)
            .unwrap()
    };
    assert!(check(9, 0x105, &[]));
    assert!(check(9, 0x101, &[]));
    assert!(!check(9, 0x103, &[]));
    assert!(!check(9, 0, &[]));
    assert!(!check(17, 0x105, &[]));
    assert!(!check(3, 0x105, &[]));
    assert!(!check(9, 0x105, &[17]));
    let params = PlanParams {
        follower: 9,
        path_type: 0x105,
        ..Default::default()
    };
    assert_eq!(
        world.segment_blocked(point, point, &params, true, &[], unknown),
        Ok(false)
    );
    assert_eq!(
        world.segment_blocked(point, point, &params, false, &[], unknown),
        Ok(true)
    );
    assert_eq!(
        world.segment_blocked(point, point, &params, false, &[17], unknown),
        Ok(false)
    );
    let all = registry(example());
    assert_eq!(all.point_blocked(point, &[], 17, 0, unknown), Ok(false));
}

#[test]
fn water_permissions_require_submerged_endpoints_in_the_visited_buckets() {
    let world = registry(Blocker {
        key: !17,
        mask: 0x80,
        ..example()
    });
    let params = PlanParams {
        path_type: 0x1000,
        follower: 7,
        ..Default::default()
    };
    let a = [255., 21.];
    let b = [280., 21.];
    assert_eq!(
        world.point_blocked(a, &[], 7, 0x1000, unknown),
        Err(Unsupported)
    );
    assert_eq!(world.point_blocked(a, &[17], 7, 0x1000, unknown), Ok(false));
    assert_eq!(
        world.point_blocked([255., 257.], &[], 7, 0x1000, unknown),
        Ok(false)
    );
    assert_eq!(
        world.segment_blocked(a, b, &params, false, &[17], unknown),
        Err(Unsupported)
    );
    assert_eq!(
        world.segment_blocked(a, b, &params, false, &[], |p| Ok(p == b)),
        Ok(false)
    );
    assert_eq!(
        world.segment_blocked(a, b, &params, false, &[], |_| Ok(false)),
        Ok(true)
    );
}

/// The sea is asked for once, by the first water shape of the buckets, even
/// if that shape is out of reach: the question can fail.
#[test]
fn a_segment_asks_for_the_sea_once_at_the_first_water_shape() {
    let water = |key: u64, x: f32| Blocker {
        key: !key,
        source: key,
        mask: 0x80,
        contours: vec![square(x, 20., 4.)],
        bounds: [x, 20., x + 4., 24.],
        ..example()
    };
    let mut world = registry(water(17, 40.));
    world.insert(water(18, 100.));
    world.insert(water(19, 120.));
    let params = PlanParams {
        path_type: 0x1000,
        follower: 7,
        ..Default::default()
    };
    let asked = std::cell::RefCell::new(Vec::new());
    let check = |a, b, dry: Result<bool, Unsupported>| {
        let answer = world.segment_blocked(a, b, &params, false, &[], |p| {
            asked.borrow_mut().push(p);
            dry
        });
        (answer, asked.take())
    };
    let [near, far] = [[90., 21.], [130., 21.]];
    assert_eq!(check(near, far, Ok(false)), (Ok(true), vec![near, far]));
    assert_eq!(check(near, far, Ok(true)), (Ok(false), vec![near]));
    let [a, b] = [[200., 200.], [210., 200.]];
    assert_eq!(check(a, b, Ok(false)), (Ok(false), vec![a, b]));
    assert_eq!(check(a, b, Err(Unsupported)), (Err(Unsupported), vec![a]));
    // A shape in the way before the first water shape answers without it.
    let mut world = registry(example());
    world.insert(water(17, 255.));
    let [a, b] = [[250., 22.], [255., 22.]];
    let answer = world.segment_blocked(a, b, &params, false, &[], unknown);
    assert_eq!(answer, Ok(true));
}

#[test]
fn expansion_is_outward_in_both_windings_and_starts_at_the_last_corner() {
    for reverse in [false, true] {
        let mut outline = square(20., 20., 4.);
        if reverse {
            outline.reverse();
        }
        let mut expected = square(19.75, 19.75, 4.5);
        if reverse {
            expected.reverse();
        }
        expected.rotate_right(1);
        contour::expand(&mut outline, 0.25).unwrap();
        assert_eq!(outline, expected);
    }
}

/// A point without an edge on either side moves with the one before it.
#[test]
fn a_point_that_repeats_moves_with_the_one_before_it() {
    let mut outline = vec![[0., 0.], [2., 0.], [2., 0.], [2., 0.], [2., 2.], [0., 2.]];
    contour::expand(&mut outline, 0.25).unwrap();
    let expected = [
        [-0.25, 2.25],
        [-0.25, -0.25],
        [2., -0.25],
        [2., -0.25],
        [2.25, 0.],
        [2.25, 2.25],
    ];
    assert_eq!(outline.len(), expected.len());
    for (moved, expected) in outline.iter().flatten().zip(expected.iter().flatten()) {
        assert!((moved - expected).abs() < 1e-5, "{outline:?}");
    }
    // The first point tested is the last one stored, with none before it.
    let mut first = vec![[0., 2.], [0., 0.], [2., 0.], [0., 2.], [0., 2.]];
    assert_eq!(contour::expand(&mut first, 0.25), Err(Unsupported));
}

#[test]
fn world_rectangle_is_half_open_and_registration_repeats_at_bucket_edges() {
    let outside = registry(Blocker {
        bounds: [511., 0., 512., 1.],
        ..example()
    });
    assert_eq!(outside.outlines().count(), 0);
    let at_edge = registry(Blocker {
        bounds: [255., 255., 256., 256.],
        ..example()
    });
    assert_eq!(at_edge.outlines().count(), 4);
    assert!(WorldBlockers::new([1., 1., 1., 2.]).is_err());
}

/// A two-metre lot translated by [30, 40]. The only object's footprint
/// starts 20 cm inside the lot. Its proxy can reach past the left edge.
pub(crate) fn placement_data(mask: u64) -> Vec<u8> {
    placement_data_on(mask, 0)
}

pub(crate) fn placement_data_on(mask: u64, floor: u32) -> Vec<u8> {
    placement_data_at(mask, floor, (5, 17), [30., 40.])
}

/// The same lot under another ID, for another owner, with its corner at `origin`.
pub(crate) fn placement_data_at(
    mask: u64,
    floor: u32,
    (lot, owner): (u32, u32),
    origin: [f32; 2],
) -> Vec<u8> {
    let mut data = vec![0; 16 + 223];
    for (at, word) in [(0, 5_u32), (4, 2), (12, 223), (20, lot)] {
        data[at..at + 4].copy_from_slice(&word.to_le_bytes());
    }
    for (matrix, sign) in [(16 + 43, -1.), (16 + 107, 1.)] {
        for (index, value) in [
            (0, 1_f32),
            (5, 1.),
            (10, 1.),
            (12, sign * origin[0]),
            (14, sign * origin[1]),
            (15, 1.),
        ] {
            let at = matrix + index * 4;
            data[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
    }
    // The padded bounds of a 2 by 2 lot.
    for (index, value) in [-0.5_f32, -0.5, 2.5, 2.5].into_iter().enumerate() {
        let at = 223 + index * 4;
        data[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    let words = [
        11_u32,
        2,
        1,
        4,
        lot,
        0,
        owner,
        0,
        1_f32.to_bits(),
        1,
        2,
        0,
        0x0600_0000,
        1,
        1,
        4,
    ];
    let mut geometry: Vec<_> = words.into_iter().flat_map(u32::to_le_bytes).collect();
    for [x, z] in square(0.2, 0.3, 1.) {
        geometry.extend(x.to_le_bytes());
        geometry.extend(z.to_le_bytes());
    }
    geometry.extend(
        [0.2_f32, 0.3, 1.2, 1.3]
            .into_iter()
            .flat_map(f32::to_le_bytes),
    );
    geometry.extend([1, 0, 0]);
    geometry.extend(
        [2_u32, 1, 1, 0.25_f32.to_bits()]
            .into_iter()
            .flat_map(u32::to_le_bytes),
    );
    geometry.extend(mask.to_le_bytes());
    geometry.push(0);
    // The floor of the shape, and next to it one without any shapes.
    let level = [2_u32, floor, 1, 0, 0, 1, 1, 0, 0, floor ^ 1, 1, 0, 0, 0, 0];
    data.extend((4 + 4 * level.len() as u32).to_le_bytes());
    data.extend((geometry.len() as u32).to_le_bytes());
    data.extend(level.into_iter().flat_map(u32::to_le_bytes));
    data.extend(geometry);
    data.extend([0; 8]);
    data
}

fn placement(
    mask: u64,
) -> (
    oh_formats::lot_routing::LotPlacement,
    oh_formats::lot_routing::Geometry,
) {
    let data = placement_data(mask);
    let lot = oh_formats::lot_routing::parse(&data).unwrap();
    (lot.placement(), lot.geometry().unwrap())
}

#[test]
fn active_proxy_brings_a_local_shape_into_the_world() {
    let mut world = WorldBlockers::new([0., 0., 512., 512.]).unwrap();
    let (lot, geometry) = placement(u64::MAX);
    world
        .add_lot_shape(lot, [2, 2], &geometry, 1, ShapeOwner::Object, None)
        .unwrap();
    assert_eq!(world.outlines().count(), 0);

    let (lot, geometry) = placement(0x80);
    world
        .add_lot_shape(lot, [2, 2], &geometry, 1, ShapeOwner::Object, None)
        .unwrap();
    let marks: Vec<_> = world
        .outlines()
        .map(|(lot, key, mask, _)| (lot, key, mask))
        .collect();
    assert_eq!(marks, [(5, 17, u64::MAX), (5, !17, 0x80)]);
    assert_eq!(
        world.point_blocked([30., 40.2], &[], 0, 0, unknown),
        Ok(true)
    );
    assert_eq!(
        world.point_blocked([0.5, 0.5], &[], 0, 0, unknown),
        Ok(false)
    );
    assert_eq!(
        world.point_blocked([30., 40.2], &[17], 0, 0x1000, unknown),
        Ok(false)
    );
}

#[test]
fn shoreline_addition_counts_the_registration_but_removal_visits_each_bucket() {
    let world = registry(example());
    assert_eq!(
        world.shore_bounds(None).collect::<Vec<_>>(),
        [example().bounds]
    );
    assert_eq!(world.shore_bounds(Some(7)).count(), 0);
    assert_eq!(world.released_bounds(7).count(), 0);
    assert_eq!(world.released_bounds(17).count(), 2);
    assert_eq!(
        registry(Blocker {
            subject: 7,
            ..example()
        })
        .released_bounds(17)
        .count(),
        0
    );
}

#[test]
fn shoreline_registration_checks_the_resolved_object_and_full_mask() {
    let (lot, geometry) = placement(0x80);
    for (owner, additions, removals) in [
        (ShapeOwner::Object, 1, 1),
        (ShapeOwner::Sim, 0, 0),
        (ShapeOwner::Other, 0, 1),
    ] {
        let mut world = WorldBlockers::new([0., 0., 512., 512.]).unwrap();
        world
            .add_lot_shape(lot, [2, 2], &geometry, 1, owner, None)
            .unwrap();
        assert_eq!(world.outlines().count(), 2);
        assert_eq!(world.shore_bounds(Some(17)).count(), additions);
        assert_eq!(world.released_bounds(17).count(), removals);
    }
}

#[test]
fn rebuilt_contours_replace_the_cached_bounds() {
    let mut world = WorldBlockers::new([0., 0., 512., 512.]).unwrap();
    let (lot, geometry) = placement(u64::MAX);
    for (x, count) in [(-0.01, 0), (-0.011, 1)] {
        let outline = [square(x, 0.3, 1.)];
        world
            .add_lot_shape(
                lot,
                [2, 2],
                &geometry,
                1,
                ShapeOwner::Object,
                Some(&outline),
            )
            .unwrap();
        assert_eq!(world.outlines().count(), count);
    }
}

/// The margins are those of a reference that reaches out of a lot.
#[cfg(native_stubs)]
#[test]
fn a_world_shape_over_the_sea_keeps_each_path_at_its_distance() {
    let mut world = WorldBlockers::new([0., 0., 512., 512.]).unwrap();
    const BOAT: u32 = 0x4101;
    let boat = path_type_mask(BOAT);
    let water = super::WaterLinks {
        references: vec![(5., boat)],
        padded: true,
    };
    let shape = vec![square(100., 100., 20.)];
    world
        .add_exterior(17, (false, 1), 0, shape, &water)
        .unwrap();
    let blocked = |x: f32, follower, path, above| {
        world.point_blocked([x, 110.], &[], follower, path, |_| Ok(above))
    };
    // The box ends the reference: its 5 m and 0.75 m for a boat.
    assert_eq!(blocked(94.3, 8, BOAT, false), Ok(true));
    assert_eq!(blocked(94.2, 8, BOAT, false), Ok(false));
    assert_eq!(blocked(94.3, 8, BOAT, true), Ok(false));
    assert_eq!(blocked(94.3, 17, BOAT, false), Ok(false));
    assert_eq!(blocked(94.3, 8, 0x101, false), Ok(false));
    assert_eq!(blocked(110., 8, 0x101, true), Ok(true));
}

#[test]
fn the_outside_owner_must_be_registered_outside_the_lot() {
    let mut world = registry(example());
    let at = |world: &WorldBlockers, ignored: &[u64]| {
        world.outside_obstruction([256., 21.], 0.25, 8, 0x101, ignored, unknown)
    };
    assert_eq!(at(&world, &[]), Ok(0));
    world.insert(Blocker {
        lot: 0,
        selector: 9,
        ..example()
    });
    assert_eq!(at(&world, &[]), Ok(0));
    world.insert(Blocker {
        lot: 0,
        selector: 20,
        ..example()
    });
    assert_eq!(at(&world, &[]), Ok(17));
    assert_eq!(at(&world, &[17]), Ok(0));
}

#[test]
fn radius_collects_sorted_distinct_owners_across_buckets() {
    let mut world = registry(example());
    world.insert(Blocker {
        key: !3,
        source: 3,
        mask: 1,
        subject: 7,
        ..example()
    });
    let check = |point, radius, contour, follower| {
        world
            .point_overlaps(point, radius, contour, follower, 0x101, unknown)
            .unwrap()
    };
    assert_eq!(check([256., 20.], 0.25, true, 7), [(5, 3), (5, 17)]);
    assert_eq!(check([256., 20.], 0.25, true, 9), [(5, 17)]);
    assert_eq!(check([256., 20.], 0.25, true, 0), [(5, 3), (5, 17)]);
    assert_eq!(check([253.75, 20.], 0.25, true, 9), [(5, 17)]);
    assert!(check([253.75, 19.75], 0.25, true, 9).is_empty());
    assert_eq!(check([253.75, 19.75], 0.25, false, 9), [(5, 17)]);
}

#[test]
fn changing_an_owner_retires_its_proxies_and_keeps_other_bucket_indices_valid() {
    let mut world = registry(example());
    world.insert(Blocker {
        key: !17,
        mask: 1,
        ..example()
    });
    world.insert(Blocker {
        key: 23,
        source: 23,
        ..example()
    });
    let mut removed = Vec::new();
    world.invalidate(17, |lot, key, mask| removed.push((lot, key, mask)));
    assert_eq!(removed, [(5, 17, u64::MAX), (5, !17, 1)]);
    assert_eq!(world.outlines().count(), 2);
    let check = |ignored: &[u64]| world.point_blocked([256., 22.], ignored, 7, 0, unknown);
    assert_eq!(check(&[]), Err(Unsupported));
    assert_eq!(check(&[17]), Ok(true));
    world.resolved(17);
    assert_eq!(
        world.point_blocked([256., 22.], &[23], 7, 0, unknown),
        Ok(false)
    );
}

#[test]
fn an_unknown_owner_with_a_known_reach_refuses_only_what_it_may_touch() {
    let mut world = registry(example());
    world.invalidate(23, |_, _, _| {});
    world.limit(23, [400., 100.], 5.);
    let params = PlanParams {
        follower: 7,
        ..PlanParams::default()
    };
    let segment = |world: &WorldBlockers, from: Point, to: Point| {
        world.segment_blocked(from, to, &params, false, &[], unknown)
    };
    // Beside the reach, although the bounding boxes meet.
    assert_eq!(segment(&world, [380., 100.], [400., 80.]), Ok(false));
    assert_eq!(
        segment(&world, [390., 104.], [410., 104.]),
        Err(Unsupported)
    );
    let point = |world: &WorldBlockers, x: f32, radius: f32| {
        world.point_overlaps([x, 100.], radius, true, 7, 0, unknown)
    };
    assert_eq!(point(&world, 413., 1.), Ok(Vec::new()));
    assert_eq!(point(&world, 413., 2.5), Err(Unsupported));
    // A known shape still answers, and the cause names an owner in reach only.
    assert_eq!(segment(&world, [256., 0.], [256., 60.]), Ok(true));
    let cause = |world: &WorldBlockers, from: Point| {
        world.segment_refusal(from, [400., 100.], &params, &[], None)
    };
    assert!(matches!(
        cause(&world, [390., 100.]),
        SegmentRefusal::UnknownOwner { owner: 23, .. }
    ));
    let far = world.segment_refusal([1., 1.], [2., 2.], &params, &[], None);
    assert_eq!(far, SegmentRefusal::Other);
    // Invalidating again without a reach refuses everywhere.
    world.invalidate(23, |_, _, _| {});
    assert_eq!(segment(&world, [1., 1.], [2., 2.]), Err(Unsupported));
    world.resolved(23);
    assert_eq!(segment(&world, [390., 100.], [410., 100.]), Ok(false));
    // An owner that had no shape in the world may bring one along.
    world.limit(23, [400., 100.], 5.);
    assert_eq!(
        segment(&world, [390., 100.], [410., 100.]),
        Err(Unsupported)
    );
    assert_eq!(segment(&world, [1., 1.], [2., 2.]), Ok(false));
}

#[test]
fn a_refused_segment_names_its_cause() {
    let mut world = registry(example());
    let params = PlanParams {
        follower: 7,
        ..PlanParams::default()
    };
    let refusal = |world: &WorldBlockers, from: Point, height| {
        world.segment_refusal(from, [256., 22.], &params, &[], height)
    };
    assert_eq!(
        refusal(&world, [f32::NAN, 0.], None),
        SegmentRefusal::NonFinite
    );
    let line = line!() + 1;
    world.invalidate(23, |_, _, _| {});
    world.invalidate(17, |_, _, _| {});
    world.invalidate(7, |_, _, _| {});
    let unknown = |refusal| match refusal {
        SegmentRefusal::UnknownOwner { owner, site } => (owner, site.line()),
        other => panic!("{other:?}"),
    };
    assert_eq!(
        unknown(refusal(&world, [250., 22.], Some([1., 2.]))),
        (17, line + 1)
    );
    let refused = world.segment_refusal([250., 22.], [256., 22.], &params, &[17], None);
    assert_eq!(unknown(refused), (23, line));
    assert_eq!(
        refused.to_string(),
        format!("stale_owner:0000000000000017@route_search/planner/world_blockers/tests.rs:{line}")
    );
    world.resolved(17);
    world.resolved(23);
    assert_eq!(
        refusal(&world, [250., 22.], Some([1., 2.])),
        SegmentRefusal::Height([1., 2.])
    );
    assert_eq!(refusal(&world, [250., 22.], None), SegmentRefusal::Other);
    assert_eq!(
        SegmentRefusal::Height([1.5, -2.]).to_string(),
        "height:1.5,-2"
    );
}
