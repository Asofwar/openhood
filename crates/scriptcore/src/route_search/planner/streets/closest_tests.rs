use super::*;

fn exit(portal: u16, point: Point) -> LotExit {
    LotExit {
        portal,
        point,
        waypoint: [7, portal],
        ..Default::default()
    }
}

fn side(lot: u64, exits: Vec<LotExit>) -> LotExits {
    LotExits {
        lot: Some(lot),
        exits,
        ..Default::default()
    }
}

fn corners(x: f32) -> [Point; 4] {
    [[x, 0.], [x, 8.], [x + 8., 8.], [x + 8., 0.]]
}

fn ranking() -> Ranking {
    let mut tuning = super::super::preferences::TUNING;
    tuning.reverse = true;
    tuning.use_boundary = true;
    tuning.short_distance = 5.;
    Ranking {
        tuning,
        points: [[2., 4.], [18., 4.]],
        options: [0, 0],
    }
}

#[test]
fn two_contacts_override_endpoint_distance_once_for_both_sides() {
    let rank = ranking();
    let mut a = side(1, vec![exit(0, [8., 7.]), exit(1, [8., 4.])]);
    let mut b = side(2, vec![exit(3, [12., 4.])]);
    rank.boundaries(
        &mut a,
        &mut b,
        |id| Ok(corners(if id == 1 { 0. } else { 12. })),
        |_, _, _| Err(Unsupported),
    )
    .unwrap();
    assert_eq!((a.boundary, b.boundary), (Some(1), Some(3)));
    assert_eq!((a.min_other, b.min_other), (4., 4.));
    assert_eq!(a.flags & SHORT, SHORT);
    assert_eq!(a.flags, b.flags);
    rank.boundaries(
        &mut b,
        &mut a,
        |_| Err(Unsupported),
        |_, _, _| Err(Unsupported),
    )
    .unwrap();
}

#[test]
fn boundary_choice_honors_zero_radius_visibility_ties_and_cost_cutoff() {
    let mut many = side(
        4,
        vec![
            LotExit {
                cost: 100000.,
                ..exit(0, [8., 4.])
            },
            exit(1, [8., 3.]),
            exit(2, [8., 5.]),
            exit(3, [8., 6.]),
        ],
    );
    many.level = 1;
    let ray = Segment([2., 4.], [11., 4.]);
    let never = |_, _, _| Err(Unsupported);
    assert_eq!(
        boundary(&many, ray, corners(0.), 0, &never).unwrap(),
        Some(1)
    );
    assert_eq!(
        boundary(&many, ray, corners(0.), 0x40, &never).unwrap(),
        None
    );
    let clear = |from: Point, to: Point, level| {
        assert_eq!(to, [8., 4.]);
        assert_eq!(level, 1);
        Ok(from[1] > 4.)
    };
    assert_eq!(
        boundary(&many, ray, corners(0.), 4, &clear).unwrap(),
        Some(2)
    );
}

#[test]
fn short_distance_cutoff_is_strict_and_can_use_endpoints_instead() {
    for (use_boundary, cutoff, expected) in
        [(true, 10., false), (true, 11., true), (false, 11., false)]
    {
        let mut rank = ranking();
        rank.tuning.use_boundary = use_boundary;
        rank.tuning.short_distance = cutoff;
        let mut a = side(1, vec![exit(1, [8., 4.])]);
        let mut b = LotExits::default();
        rank.boundaries(
            &mut a,
            &mut b,
            |_| Ok(corners(0.)),
            |_, _, _| Err(Unsupported),
        )
        .unwrap();
        assert_eq!(a.min_other, 10.);
        assert_eq!(a.flags & SHORT != 0, expected);
        assert_eq!(b.flags & SHORT != 0, expected);
    }
}

#[test]
fn a_short_path_may_promote_the_boundary_without_unmarking_the_main_exit() {
    let mut rank = ranking();
    rank.options[0] = 1;
    let mut a = side(
        1,
        vec![
            LotExit {
                main: true,
                ..exit(3, [0., 4.])
            },
            exit(9, [8., 4.]),
        ],
    );
    a.flags = ENTRANCE | SHORT | CHOOSE_OWN;
    a.main = Some(3);
    a.boundary = Some(9);
    let mut forced = a.clone();
    assert!(!rank
        .entrance(&mut a, [8., 8.], false, || Err(Unsupported))
        .unwrap());
    assert_eq!(a.flags, ENTRANCE | SHORT | SUBSTITUTE | FAR);
    assert!(a.exits.iter().all(|e| e.main));
    assert!(rank
        .entrance(&mut forced, [8., 8.], true, || Err(Unsupported))
        .unwrap());
    assert_eq!(forced.flags, ENTRANCE | SHORT);
    assert!(!forced.exits[1].main);
}

#[test]
fn an_indoor_start_on_a_long_path_extends_the_entrance_distance() {
    let mut rank = ranking();
    rank.options[0] = 1;
    let mut a = side(
        1,
        vec![LotExit {
            main: true,
            ..exit(3, [8., 4.])
        }],
    );
    a.flags = ENTRANCE;
    a.main = Some(3);
    rank.entrance(&mut a, [8., 8.], false, || Ok(4)).unwrap();
    assert_ne!(a.flags & FAR, 0);
    rank.entrance(&mut a, [8., 8.], false, || Ok(5)).unwrap();
    assert_eq!(a.flags & FAR, 0);
}

#[test]
fn endpoint_projection_detour_and_heading_affect_the_entire_sorted_list() {
    let rank = ranking();
    let mut a = side(
        1,
        vec![
            LotExit {
                own: 5.,
                ..exit(1, [2., -1.])
            },
            LotExit {
                own: 4.,
                ..exit(2, [6., 4.])
            },
            LotExit {
                own: 5.,
                ..exit(3, [2., 9.])
            },
        ],
    );
    a.flags = CHOOSE_OWN;
    let mut b = LotExits::default();
    let best = rank
        .score(&mut a, &mut b, false, Some([0., 0., 0., 1.]), None, |_| {
            Err(Unsupported)
        })
        .unwrap();
    assert_eq!(best, [7, 3]);
    assert_eq!(
        a.exits
            .iter()
            .map(|e| (e.portal, e.cost))
            .collect::<Vec<_>>(),
        [(3, 15.), (2, 104.), (1, 215.)]
    );
    assert_eq!(detour([20., 4.], rank.points), 2.);
    assert_eq!(detour([0., 4.], rank.points), 2.);
    assert_eq!(detour([2., 4.], [[5., 8.]; 2]), 5.);
}

#[test]
fn a_shore_match_is_consumed_in_table_order_and_propagates_to_the_other_side() {
    let rank = ranking();
    let mut a = side(
        1,
        (0..4)
            .map(|i| LotExit {
                other: 10.,
                ..exit(i, [8., 4.])
            })
            .collect(),
    );
    a.flags = LOOK_OTHER;
    let mut b = LotExits::default();
    let water = Water {
        region: 0,
        component: 9,
    };
    let best = rank
        .score(&mut a, &mut b, false, None, Some(water), |e| {
            Ok(Access {
                shore: e.portal < 2,
                wet: true,
                component: if e.portal == 3 { 9 } else { 8 },
            })
        })
        .unwrap();
    assert_eq!(best, [7, 0]);
    assert_eq!(
        a.exits
            .iter()
            .map(|e| (e.portal, e.cost))
            .collect::<Vec<_>>(),
        [(0, 10.), (3, 10.), (1, 20.), (2, 20.)]
    );
    assert_eq!(b.flags, LOOK_OWN);
}

#[test]
fn a_wet_endpoint_needs_a_live_shore_and_the_entrance_penalty_is_applied_last() {
    let rank = ranking();
    let mut a = side(
        1,
        vec![
            LotExit {
                other: 5.,
                ..exit(0, [8., 4.])
            },
            LotExit {
                other: 8.,
                main: true,
                ..exit(1, [8., 4.])
            },
        ],
    );
    a.flags = LOOK_OWN;
    let mut b = LotExits::default();
    let water = Water {
        region: 4,
        component: u8::MAX,
    };
    let best = rank
        .score(&mut a, &mut b, true, None, Some(water), |e| {
            Ok(Access {
                shore: true,
                wet: e.portal == 1,
                component: u8::MAX,
            })
        })
        .unwrap();
    assert_eq!(best, [7, 1]);
    assert_eq!(a.exits[0].cost, 8.);
    assert_eq!(a.exits[1].cost, 100010.);
    assert_eq!(b.flags, 0);
}
