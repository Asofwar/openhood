use oh_sim::{
    city_route::{plan_trip, CityRouteError, LotEndpoint},
    navigation::Location,
};
use oh_ui::{
    lot_data::demo::courtyard_navigation,
    neighborhood::{demo, CityStream, StreamSettings},
};
use oh_world::streets::TravelMode;

#[test]
fn cedar_route_joins_the_courtyard_routes_at_both_entrances() -> anyhow::Result<()> {
    let city = demo::cedar_landing()?;
    let mut streets = demo::cedar_streets(&city)?;
    let home = demo::load_lot(city.lot(1).unwrap().1)?;
    let school = demo::load_lot(city.lot(15).unwrap().1)?;
    let home_navigation = courtyard_navigation(&home)?;
    let school_navigation = courtyard_navigation(&school)?;
    let origin = LotEndpoint {
        lot: 1,
        location: Location::new(1, [12., 15.]),
        navigation: &home_navigation,
    };
    let destination = LotEndpoint {
        lot: 15,
        location: Location::new(1, [12., 15.]),
        navigation: &school_navigation,
    };

    let route = plan_trip(&mut streets, origin, destination, TravelMode::Foot)?;
    assert!(route.street.edges.len() >= 6);
    assert_eq!(route.departure.waypoints().last().unwrap().position[2], 18.);
    assert_eq!(route.arrival.waypoints().first().unwrap().position[2], 18.);
    assert_eq!(route.arrival.waypoints().last().unwrap().position[2], 15.);
    assert_eq!(route.departure_join[0], [18., 24.]);
    assert_eq!(route.arrival_join[1], [170., 100.]);
    Ok(())
}

#[test]
fn an_unreachable_indoor_destination_reports_the_arrival_leg() -> anyhow::Result<()> {
    let city = demo::cedar_landing()?;
    let mut streets = demo::cedar_streets(&city)?;
    let home = demo::load_lot(city.lot(1).unwrap().1)?;
    let navigation = courtyard_navigation(&home)?;
    let origin = LotEndpoint {
        lot: 1,
        location: Location::new(1, [12., 15.]),
        navigation: &navigation,
    };
    let destination = LotEndpoint {
        lot: 15,
        location: Location::new(1, [-20., -20.]),
        navigation: &navigation,
    };
    assert!(matches!(
        plan_trip(&mut streets, origin, destination, TravelMode::Vehicle),
        Err(CityRouteError::Arrival { lot: 15, .. })
    ));
    Ok(())
}

#[test]
fn street_routes_survive_when_the_origin_cell_is_unloaded() -> anyhow::Result<()> {
    let city = demo::cedar_landing()?;
    let mut streets = demo::cedar_streets(&city)?;
    let initial = streets.route(demo::HOME_LOT, demo::EAST_LOT, TravelMode::Vehicle)?;
    let directory = tempfile::tempdir()?;
    let mut stream = CityStream::new(
        city,
        directory.path(),
        StreamSettings {
            radius: 1,
            workers: 1,
            budget_bytes: 4 * 1024 * 1024,
        },
        demo::load_lot,
    )?;
    stream.update([161., 98.], &[])?;
    assert!(stream.requested().any(|coord| coord == [4, 2]));
    assert!(stream.requested().all(|coord| coord != [0, 0]));
    let first = initial.edges[0];
    assert_eq!(streets.set_edge_open(first, false)?.len(), 1);
    let detour = streets.route(demo::HOME_LOT, demo::EAST_LOT, TravelMode::Vehicle)?;
    assert!(!detour.edges.contains(&first));
    Ok(())
}
