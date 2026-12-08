use oh_sim::navigation::{
    Agent, Direction, Footprint, Location, Navigation, RouteError, Transition,
};
use oh_tools::lot_data::demo::{courtyard, courtyard_navigation};

const START: Location = Location::new(1, [12., 15.]);
const GOALS: [Location; 2] = [Location::new(2, [16., 8.8]), Location::new(2, [12., 7.])];
const STAIRS: Transition = Transition {
    id: 21,
    from: Location::new(1, [15.2, 11.8]),
    to: Location::new(2, [15.2, 7.7]),
    direction: Direction::Forward,
    through: None,
    surface: oh_sim::navigation::TransitionSurface::Ramp,
};

#[test]
fn enters_demo_through_the_door_and_climbs_the_authored_stairs() -> anyhow::Result<()> {
    let lot = courtyard();
    let mut nav = courtyard_navigation(&lot)?;
    let route = nav.route(START, &GOALS)?;
    let points = route.waypoints();
    assert_eq!(points.first().unwrap().position[2], 15.);
    assert_eq!(points.last().unwrap().position, [12., 3.12, 7.]);
    let entry = points
        .windows(2)
        .find(|pair| pair[0].position[2] >= 13. && pair[1].position[2] < 13.)
        .expect("crosses the south wall");
    assert!((11.2..=12.8).contains(&entry[1].position[0]));
    assert!(points
        .iter()
        .any(|p| p.transition.is_some() && p.level == 2));
    assert_eq!(route, nav.route(START, &GOALS)?);
    assert!(nav
        .route(GOALS[1], &[START])?
        .waypoints()
        .iter()
        .any(|p| p.transition.is_some() && p.level == 1));

    let door = Footprint {
        level: 1,
        min: [10.7, 12.9],
        max: [13.3, 13.1],
    };
    assert!(nav.set_obstacle(99, Some(door))? > 0);
    assert!(!nav.route_is_open(&route, 0));
    assert_eq!(nav.route(START, &GOALS), Err(RouteError::Isolated));
    assert!(nav.set_obstacle(99, None)? > 0);
    assert!(nav.route_is_open(&route, 0));
    assert_eq!(route, nav.route(START, &GOALS)?);
    let stairs = Footprint {
        level: 2,
        min: [14.7, 7.3],
        max: [15.7, 7.9],
    };
    nav.set_obstacle(100, Some(stairs))?;
    assert!(!nav.route_is_open(&route, 0));
    assert_eq!(nav.route(START, &GOALS), Err(RouteError::Isolated));
    Ok(())
}

#[test]
fn reports_a_narrow_door_and_invalid_inputs() -> anyhow::Result<()> {
    let mut lot = courtyard();
    lot.walls
        .iter_mut()
        .find(|wall| wall.id == 12)
        .unwrap()
        .openings[0]
        .along = [0.48, 0.52];
    let nav = Navigation::build(&lot, Agent::default(), &[STAIRS], &[])?;
    assert_eq!(nav.route(START, &GOALS), Err(RouteError::NarrowOpening));
    assert_eq!(
        nav.route(Location::new(15, [0., 0.]), &GOALS),
        Err(RouteError::InvalidEndpoint)
    );
    assert_eq!(nav.route(START, &[]), Err(RouteError::InvalidEndpoint));
    assert!(Navigation::build(
        &lot,
        Agent {
            radius: f32::NAN,
            ..Agent::default()
        },
        &[],
        &[]
    )
    .is_err());
    Ok(())
}

#[test]
fn uses_exact_door_centers_between_samples_and_obeys_direction() -> anyhow::Result<()> {
    let mut lot = courtyard();
    let wall = lot.walls.iter_mut().find(|wall| wall.id == 12).unwrap();
    let mut upper = wall.openings[0];
    upper.along = [0.4675, 0.5325];
    upper.vertical[0] = 1.5;
    wall.openings[0].along = upper.along;
    wall.openings[0].vertical[1] = 1.6;
    wall.openings.push(upper);
    let nav = Navigation::build(&lot, Agent::default(), &[STAIRS], &[])?;
    let route = nav.route(START, &GOALS)?;
    let crossing = route
        .waypoints()
        .windows(2)
        .find(|pair| pair[0].position[2] >= 13. && pair[1].position[2] < 13.)
        .expect("crosses the south wall");
    assert_eq!(
        [crossing[0].position[0], crossing[1].position[0]],
        [12., 12.]
    );
    assert_eq!(nav.route(GOALS[1], &[START]), Err(RouteError::Isolated));
    Ok(())
}

#[test]
fn terrain_slope_and_local_obstacles_affect_active_routes() -> anyhow::Result<()> {
    let mut lot = courtyard();
    lot.levels.clear();
    lot.rooms.clear();
    lot.floors.clear();
    lot.walls.clear();
    lot.roofs.clear();
    lot.objects.clear();
    lot.terrain.layers.clear();
    lot.size = [6, 5];
    lot.terrain.heights = vec![0.; 7 * 6];
    let start = Location::new(0, [1., 2.5]);
    let target = Location::new(0, [5., 2.5]);
    let mut nav = Navigation::build(&lot, Agent::default(), &[], &[])?;
    assert_eq!(nav.route(start, &[start])?.waypoints().len(), 1);
    let direct = nav.route(start, &[target])?;
    let affected = nav.set_obstacle(
        1,
        Some(Footprint {
            level: 0,
            min: [2.65, 1.7],
            max: [3.35, 3.3],
        }),
    )?;
    assert!((1..=150).contains(&affected));
    assert!(!nav.route_is_open(&direct, 0));
    let detour = nav.route(start, &[target])?;
    assert_ne!(detour, direct);
    assert!(nav.route_is_open(&detour, 0));
    for row in lot.terrain.heights.as_chunks_mut::<7>().0 {
        row[3] = 2.;
    }
    let nav = Navigation::build(&lot, Agent::default(), &[], &[])?;
    assert_eq!(nav.route(start, &[target]), Err(RouteError::Isolated));
    Ok(())
}
