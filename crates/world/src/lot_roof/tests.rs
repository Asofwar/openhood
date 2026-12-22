use super::*;

fn piece(kind: u32, end: [f32; 2]) -> Piece {
    Piece::new(
        RoofShape {
            kind,
            start: [10.; 2],
            end,
            rise: 0.5,
            square_ridge_x: true,
        },
        1,
        3.,
        [40.; 2],
    )
    .unwrap()
}

fn close(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 1e-5, "{actual} vs {expected}");
}

#[test]
fn a_mansard_limits_the_ridge_without_raising_the_eave() {
    let roof = piece(4, [20., 20.]);
    close(roof.height([9.5, 15.], None).unwrap(), 2.58);
    close(roof.height([10., 15.], None).unwrap(), 3.08);
    close(roof.height([13., 15.], None).unwrap(), 6.08);
    close(roof.height([15., 15.], None).unwrap(), 6.08);
    close(
        roof.with_rise(1.)
            .unwrap()
            .height([11., 15.], None)
            .unwrap(),
        4.08,
    );
    assert_eq!(piece(4, [20., 16.]).shape.kind, 5);
    assert_eq!(piece(27, [20., 16.]).shape.kind, 21);
    assert_eq!(piece(30, [18., 18.]).shape.kind, 9);
    assert_eq!(piece(29, [18., 18.]).shape.kind, 22);
}

#[test]
fn diagonal_pieces_interpolate_between_the_expanded_tips() {
    let roof = piece(13, [20., 10.]);
    assert!(!roof.covers([10., 5.]));
    assert_eq!(roof.height([10., 5.], None), None);
    let mid = roof.height([15., 10.], None).unwrap();
    close(mid, 2.58 + 6. * std::f32::consts::FRAC_1_SQRT_2);
    close(mid, height(roof.shape, roof.base, [40.; 2], None).unwrap());
    let point = roof.sample([0.5, 0.5]).unwrap();
    assert!(roof.covers(point));
    assert!(roof.height(point, None).unwrap() < mid);
    let [x, y, z] = roof
        .vertex([0, roof.grid().unwrap().cells[1]], None)
        .unwrap();
    close(roof.mesh_height([x, z], None).unwrap(), y);
}

#[test]
fn profiles_keep_indices_case_and_independent_section_limits() {
    let profiles = Profiles::parse(
        "\u{feff}[pagodagablecurves]\n\
        first = (0,0) (1,1)\n\
        damaged = (0,0) (1,)\n\
        last = (0,0) (1,0.5) ; smaller peak\n\
        [PagodaHalfGableCurves]\nonly = (0,0) (0.5,0.2) (0.5,0.25) (1,1)\n",
        0,
    );
    let roof = piece(18, [20., 14.]);
    let peak = |p: &Profiles| roof.height([15., 12.], Some(p));
    close(peak(&profiles).unwrap(), 6.33);
    assert_eq!(peak(&profiles.select(1)), None);
    let high_index = profiles.select(u32::MAX);
    close(peak(&high_index).unwrap(), 4.455);
    close(
        high_index.sample("PagodaHalfGableCurves", 0.5).unwrap(),
        0.25,
    );
    close(peak(&profiles).unwrap(), 6.33);
}

#[test]
fn a_hip_blends_toward_the_centre_of_each_face_for_at_most_nine_steps() {
    let profiles = Profiles::parse(
        "[PagodaHippedCenterCurves]\ncentre=(0,0) (1,0)\n\
        [PagodaHippedCornerCurves]\ncorner=(0,1) (1,1)\n",
        0,
    );
    let roof = piece(21, [30., 14.]);
    let at = |p| roof.height(p, Some(&profiles)).unwrap();
    close(at([11., 9.]), 3. + 3.75 * (5. / 9.) * (5. / 9.));
    close(at([9., 11.]), 3. + 3.75 / 9.);
    close(at([13.5, 9.]), 3.);
    close(at([29., 15.]), at([11., 9.]));
}

#[test]
fn clipping_one_gable_eave_to_the_lot_keeps_both_central_rows_at_the_ridge() {
    let shape = RoofShape {
        kind: 18,
        start: [10., 0.],
        end: [20., 4.],
        rise: 0.5,
        square_ridge_x: true,
    };
    let roof = Piece::new(shape, 1, 3., [40.; 2]).unwrap();
    let profiles = Profiles::parse("[PagodaGableCurves]\na=(0,0) (1,1)", 0);
    for z in [2.5, 2.75, 3.] {
        close(roof.height([15., z], Some(&profiles)).unwrap(), 5.58);
    }
}

#[test]
fn a_projection_uses_the_round_bounding_square_but_placement_uses_the_outline() {
    for kind in [7, 8, 9] {
        let roof = piece(kind, [14., 14.]);
        let centre = [12., 12.];
        close(
            roof.height(centre, None).unwrap(),
            height(roof.shape, 3., [40.; 2], None).unwrap(),
        );
        let outer = [15.4, 15.4];
        assert!(!roof.covers(outer));
        let h = roof.height(outer, None).unwrap();
        if kind == 7 {
            assert!(h < 3.);
        } else {
            close(h, 3.);
        }
        assert_eq!(roof.height([16., 12.], None), None);
        for uv in [[0., 0.], [0.15, 0.4], [0.875, 0.8]] {
            let point = roof.sample(uv).unwrap();
            assert!(roof.covers(point));
        }
    }
}

#[test]
fn octagonal_pagoda_blends_faces_and_corners_beside_the_truncated_top() {
    let profiles = Profiles::parse(
        "[PagodaOctagonalMansardCenterCurves]\na=(0,0) (1,1)\n\
        [PagodaOctagonalMansardCornerCurves]\na=(0,0.125) (1,1)\n",
        0,
    );
    let roof = piece(29, [22., 22.]);
    close(roof.height([16., 16.], Some(&profiles)).unwrap(), 6.);
    assert!(!roof.covers([6., 6.]));
    assert_eq!(roof.height([22., 16.], None), None);
    let slope = roof.height([22., 16.], Some(&profiles)).unwrap();
    assert!((3.0..6.).contains(&slope));
}

#[test]
fn a_roof_shelters_without_its_eaves_and_a_round_one_by_whole_tiles() {
    let shape = |kind| RoofShape {
        kind,
        start: [2.; 2],
        end: [10.; 2],
        rise: 0.5,
        square_ridge_x: true,
    };
    let lot = [40.; 2];
    for (point, inside) in [([2.1, 6.], true), ([1.9, 6.], false)] {
        assert_eq!(shelters(shape(5), lot, point), inside, "{point:?}");
    }
    // The rim is a circle around (6, 6), the octagon stands on the middle
    // of the tile there and is 11 tiles wide.
    for (point, inside) in [
        ([1.1, 6.5], true),
        ([0.9, 6.5], false),
        ([11.9, 6.5], true),
        ([12.1, 6.5], false),
        ([2.4, 2.5], false),
        ([3.5, 3.5], true),
    ] {
        assert_eq!(shelters(shape(8), lot, point), inside, "{point:?}");
    }
}

/// The lot edge cuts the eaves on the x side only. From exactly 9 m the
/// flat top is built and the longer side counts, below that always x.
#[test]
fn a_built_mansard_shelters_by_its_longer_side() {
    for (size, z, inside, outside) in [
        ([10., 10.], 15.5, 12.9, 13.1),
        ([8., 9.], 14.5, 11.9, 12.1),
        ([8., 8.9], 14.45, 9.7, 9.8),
    ] {
        let shape = RoofShape {
            kind: 30,
            start: [0., 10.],
            end: [size[0], 10. + size[1]],
            rise: 0.5,
            square_ridge_x: true,
        };
        assert!(shelters(shape, [40.; 2], [inside, z]), "{size:?}");
        assert!(!shelters(shape, [40.; 2], [outside, z]), "{size:?}");
    }
}
