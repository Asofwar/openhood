use oh_world::streets::{Entrance, StreetNetwork, StreetRoute, StreetRouteError, TravelMode};
use thiserror::Error;

use crate::navigation::{Location, Navigation, Route, RouteError};

/// An actor's origin or destination on its lot's navigation mesh.
#[derive(Clone, Copy)]
pub struct LotEndpoint<'a> {
    pub lot: u32,
    pub location: Location,
    pub navigation: &'a Navigation,
}

/// Indoor routes at both ends of an outdoor route, with world-space connection segments.
pub struct CityRoute {
    pub departure: Route,
    pub departure_join: [[f64; 2]; 2],
    pub street: StreetRoute,
    pub arrival_join: [[f64; 2]; 2],
    pub arrival: Route,
}

/// Diagnoses which part of a lot-to-lot trip is inaccessible.
#[derive(Debug, Error)]
pub enum CityRouteError {
    #[error("city trips require two different lots")]
    SameLot,
    #[error(transparent)]
    Street(#[from] StreetRouteError),
    #[error("cannot reach the entrance from inside lot {lot}: {source}")]
    Departure { lot: u32, source: RouteError },
    #[error("cannot reach the destination from the entrance of lot {lot}: {source}")]
    Arrival { lot: u32, source: RouteError },
}

/// Connects the route between stable lot entrances to their actual navmeshes.
pub fn plan_trip(
    streets: &mut StreetNetwork,
    origin: LotEndpoint<'_>,
    destination: LotEndpoint<'_>,
    mode: TravelMode,
) -> Result<CityRoute, CityRouteError> {
    if origin.lot == destination.lot {
        return Err(CityRouteError::SameLot);
    }
    let street = streets.route(origin.lot, destination.lot, mode)?;
    let origin_entry = streets.entrance(origin.lot).unwrap();
    let destination_entry = streets.entrance(destination.lot).unwrap();
    let departure = origin
        .navigation
        .route(origin.location, &[local(origin_entry)])
        .map_err(|source| CityRouteError::Departure {
            lot: origin.lot,
            source,
        })?;
    let arrival = destination
        .navigation
        .route(local(destination_entry), &[destination.location])
        .map_err(|source| CityRouteError::Arrival {
            lot: destination.lot,
            source,
        })?;
    let node_pos = |id| {
        streets
            .node(id)
            .unwrap()
            .xz_cm
            .map(|axis| f64::from(axis) / 100.)
    };
    let departure_join = [
        streets.entrance_position(origin.lot).unwrap(),
        node_pos(street.nodes[0]),
    ];
    let arrival_join = [
        node_pos(*street.nodes.last().unwrap()),
        streets.entrance_position(destination.lot).unwrap(),
    ];
    Ok(CityRoute {
        departure,
        departure_join,
        street,
        arrival_join,
        arrival,
    })
}

fn local(entrance: &Entrance) -> Location {
    Location::new(
        entrance.level,
        entrance.local_xz_cm.map(|axis| axis as f32 / 100.),
    )
}
