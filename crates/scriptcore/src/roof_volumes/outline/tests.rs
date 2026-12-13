use super::*;

fn shape(kind: u32) -> RoofShape {
    RoofShape {
        kind,
        start: [6., 6.],
        end: [14., 10.],
        rise: 0.5,
        square_ridge_x: true,
    }
}

#[test]
fn rectangles_distinguish_current_storey_from_upper_eaves() {
    for kind in [1, 2, 3, 4, 5, 6, 18, 19, 20, 21, 27] {
        let check = |x, eaves| contains(shape(kind), [24.; 2], [x, 8.], eaves);
        assert!(check(6., false));
        assert!(!check(5.99, false));
        assert!(check(5.5, true));
        assert_eq!(check(4.5, true), kind >= 18);
        assert!(!check(4.49, true));
        assert!(check(14., false));
    }
    for kind in [3, 6, 20] {
        let test = |roof, z| contains(roof, [24.; 2], [10., z], true);
        let mut roof = shape(kind);
        assert!(test(roof, 5.75));
        assert!(!test(roof, 10.25));
        std::mem::swap(&mut roof.start, &mut roof.end);
        assert!(!test(roof, 5.75));
        assert!(test(roof, 10.25));
    }
}

#[test]
fn diamonds_exclude_box_corners_and_turn_with_the_authored_diagonal() {
    for kind in [10, 11, 12, 13, 14, 17, 23, 24, 25, 26, 28] {
        let mut roof = shape(kind);
        roof.end = [14., 6.];
        let hit = |p, eaves| contains(roof, [24.; 2], p, eaves);
        assert!(hit([10., 6.], false));
        assert!(hit([8., 4.], false));
        assert!(!hit([6., 2.], true));
        assert!(!hit([10., 1.5], false));
        assert!(hit([10., 1.5], true));
        assert!(!hit([5., 6.], true));
        assert!(hit([15., 6.], true));
        roof.start = [10., 10.];
        roof.end = [10., 2.];
        assert!(contains(roof, [24.; 2], [8., 4.], false));
        assert!(!contains(roof, [24.; 2], [6., 2.], true));
    }
}

#[test]
fn round_and_octagonal_roofs_use_their_profiles_even_on_the_same_floor() {
    for kind in [7, 8, 9, 22, 29, 30] {
        let mut roof = shape(kind);
        roof.end = [14., 14.];
        let hit = |p| contains(roof, [24.; 2], p, false);
        assert!(hit([10., 10.]));
        assert!(hit([10., 4.]));
        assert!(!hit([3., 3.]));
        assert_eq!(hit([10., 3.]), matches!(kind, 22 | 29));
        assert_eq!(hit([16., 12.5]), matches!(kind, 9 | 22 | 29 | 30));
    }
    for kind in [29, 30] {
        let mut roof = shape(kind);
        roof.end = [16., 16.];
        assert!(contains(roof, [24.; 2], [11., 11.], false));
        assert!(contains(roof, [24.; 2], [11., 5.], false));
        assert!(!contains(roof, [24.; 2], [0., 0.], true));
    }
}

#[test]
fn circular_outlines_clip_to_the_nearest_lot_boundary() {
    let mut roof = shape(8);
    roof.start = [0., 4.];
    roof.end = [4., 8.];
    assert!(contains(roof, [24.; 2], [4., 6.], false));
    assert!(!contains(roof, [24.; 2], [4.001, 6.], true));
    for kind in [0, 15, 16, 31] {
        assert!(!contains(shape(kind), [24.; 2], [10., 8.], true));
    }
}
