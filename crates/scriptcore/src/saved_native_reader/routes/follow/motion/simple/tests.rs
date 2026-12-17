use super::*;

const ZERO: [f32; 3] = [0.; 3];
const IDENTITY: [f32; 4] = [0., 0., 0., 1.];
const EAST: [f32; 3] = [1., 0., 0.];

fn path(points: &[[f32; 3]]) -> RoutingPath {
    let mut path = RoutingPath::from_points(points);
    for (node, pair) in path.nodes.iter_mut().zip(points.windows(2)) {
        let [x, y, z] = std::array::from_fn(|i| pair[1][i] - pair[0][i]);
        (node.direction, node.length) = segments::normalize([x, y, z, 0.]);
    }
    path.finalize();
    path
}

fn close(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 1e-6, "{actual} != {expected}");
}

#[test]
fn nominal_step_advances_only_the_projection_while_the_body_uses_real_time() {
    let route = path(&[ZERO, [10., 0., 0.]]);
    let mut cursor = Cursor::default();
    let mut body = Simple::new(0.5, 0., None);
    let first = body
        .step(&mut cursor, &route, 0.001, None, ZERO, IDENTITY)
        .unwrap();
    close(first.distance, 0.01);
    assert_eq!(first.projected, Some(0));
    close(first.position[0], 0.0005);
    assert_eq!(first.rotation, IDENTITY);
    let second = body
        .step(
            &mut cursor,
            &route,
            1.,
            None,
            first.position,
            first.rotation,
        )
        .unwrap();
    close(second.distance, 0.16);
    close(second.position[0], 0.5005);
    close(second.rotation[1], std::f32::consts::FRAC_1_SQRT_2);
    assert!(!second.finished && !second.stopped);
}

#[test]
fn steering_seeks_the_point_beyond_a_turn_but_reports_the_current_segment() {
    let route = path(&[ZERO, EAST, [1., 0., 3.]]);
    let mut body = Simple::new(2., 0., None);
    let step = body
        .step(
            &mut Cursor::default(),
            &route,
            0.25,
            None,
            [0.75, 0., 0.],
            IDENTITY,
        )
        .unwrap();
    let delta = 0.5 * std::f32::consts::FRAC_1_SQRT_2;
    close(step.position[0], 0.75 + delta);
    close(step.position[2], delta);
    close(step.distance, 0.75);
    assert_eq!(step.projected, Some(0));
}

#[test]
fn explicit_stop_still_projects_and_preserves_the_pose() {
    let route = path(&[ZERO, EAST, [2., 0., 0.]]);
    for mode in [0, 1, 2] {
        let mut body = Simple::new(10., 0., None);
        let here = [1.25, 0., 0.];
        let step = body
            .step(
                &mut Cursor::default(),
                &route,
                0.1,
                Some(mode),
                here,
                IDENTITY,
            )
            .unwrap();
        assert!(step.stopped && !step.finished);
        assert_eq!(step.projected, Some(1));
        close(step.distance, 1.25);
        assert_eq!(step.position, here);
        assert_eq!(step.rotation, IDENTITY);
    }
}

#[test]
fn a_fresh_body_can_move_the_last_centimetres_before_reporting_completion() {
    let mut route = path(&[ZERO, EAST]);
    route.rotation = [0., 1., 0., 0.];
    let mut cursor = Cursor::default();
    let mut body = Simple::new(2., 0., None);
    let last = body
        .step(&mut cursor, &route, 0.1, None, [0.95, 0., 0.], IDENTITY)
        .unwrap();
    assert!(!last.finished);
    close(last.position[0], 1.);
    close(body.velocity[0], 0.5);
    assert_eq!(&body.velocity[1..], &[0., 0.]);
    let end = body
        .step(&mut cursor, &route, 0.1, None, last.position, last.rotation)
        .unwrap();
    assert!(end.finished && !end.stopped);
    assert_eq!(end.position, route.end_point().unwrap());
    assert_eq!(end.rotation, route.rotation);
    assert_eq!(end.projected, Some(1));
}

#[test]
fn a_positive_rear_offset_shortens_only_the_seek_target_and_endpoint() {
    let route = path(&[ZERO, [2., 0., 0.]]);
    let mut body = Simple::new(2., 0.5, None);
    let actual = body
        .step(
            &mut Cursor::default(),
            &route,
            0.1,
            None,
            [1.75, 0., 0.],
            IDENTITY,
        )
        .unwrap();
    close(actual.position[0], 1.5);
    close(actual.distance, 1.75);
    assert!(actual.finished);
    assert_eq!(actual.rotation, IDENTITY);
    for offset in [-1., 2., 2.5] {
        let mut body = Simple::new(2., offset, None);
        let step = body
            .step(&mut Cursor::default(), &route, 0.1, None, EAST, IDENTITY)
            .unwrap();
        assert!(!step.finished);
        close(step.position[0], 1.2);
    }
}

#[test]
fn zero_horizontal_steering_requests_a_stop_for_the_next_tick() {
    let route = path(&[ZERO, [0., 2., 0.]]);
    let mut cursor = Cursor::default();
    let mut body = Simple::new(1., 0., None);
    let first = body
        .step(&mut cursor, &route, 0.1, None, ZERO, IDENTITY)
        .unwrap();
    assert_eq!(first.position, ZERO);
    assert!(!first.finished && !first.stopped);
    let second = body
        .step(&mut cursor, &route, 0.1, None, ZERO, IDENTITY)
        .unwrap();
    assert!(second.finished && !second.stopped);
    assert_eq!(second.position, route.end_point().unwrap());
}

#[test]
fn only_a_sim_excludes_vertical_motion_from_the_turn() {
    let route = path(&[ZERO, [0., 3., 4.]]);
    let mut body = Simple::new(1., 0., None);
    let mut sim = body.clone();
    sim.is_sim = true;
    let other = body
        .step(&mut Cursor::default(), &route, 0.25, None, ZERO, IDENTITY)
        .unwrap();
    let walk = sim
        .step(&mut Cursor::default(), &route, 0.25, None, ZERO, IDENTITY)
        .unwrap();
    assert_eq!(other.position, walk.position);
    close(walk.position[1], 0.15);
    close(walk.position[2], 0.2);
    close(walk.rotation[0], 0.);
    assert!(other.rotation[0] < -0.25);
}
