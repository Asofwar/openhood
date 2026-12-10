use oh_sim::traffic::{Traffic, TrafficCheckpoint, TrafficEventKind, TripRequest};
use oh_world::{
    neighborhood::{CellSpec, LotPlacement, Neighborhood, NeighborhoodSpec},
    streets::{
        Entrance, StreetEdge, StreetKind, StreetNetwork, StreetNode, StreetSpec, TravelMode,
    },
};

fn streets() -> anyhow::Result<StreetNetwork> {
    let city = Neighborhood::new(NeighborhoodSpec {
        version: 1,
        name: "Crossing test".into(),
        cell_size: 38,
        cells: vec![CellSpec {
            coord: [0, 0],
            lots: (1..=4)
                .map(|id| LotPlacement {
                    id,
                    offset: [id, 2],
                    source: "courtyard".into(),
                })
                .collect(),
        }],
    })?;
    StreetNetwork::new(
        &city,
        StreetSpec {
            version: 1,
            nodes: vec![
                StreetNode {
                    id: 1,
                    xz_cm: [600, 1000],
                },
                StreetNode {
                    id: 2,
                    xz_cm: [2600, 1000],
                },
                StreetNode {
                    id: 3,
                    xz_cm: [1600, 0],
                },
                StreetNode {
                    id: 4,
                    xz_cm: [1600, 2000],
                },
            ],
            edges: vec![
                StreetEdge {
                    id: 1,
                    from: 1,
                    to: 2,
                    kind: StreetKind::Road,
                },
                StreetEdge {
                    id: 2,
                    from: 2,
                    to: 1,
                    kind: StreetKind::Road,
                },
                StreetEdge {
                    id: 3,
                    from: 3,
                    to: 4,
                    kind: StreetKind::Crossing,
                },
            ],
            entrances: (1..=4)
                .map(|lot| Entrance {
                    lot,
                    walk_node: lot,
                    drive_node: (lot < 3).then_some(lot),
                    level: 1,
                    local_xz_cm: [0, 0],
                })
                .collect(),
        },
    )
}

#[test]
fn crossing_and_opposing_drivers_serialize_and_resume_deterministically() -> anyhow::Result<()> {
    let mut streets = streets()?;
    let mut traffic = Traffic::default();
    for (owner, origin, destination, mode) in [
        (1, 1, 2, TravelMode::Vehicle),
        (2, 3, 4, TravelMode::Foot),
        (3, 2, 1, TravelMode::Vehicle),
    ] {
        traffic.start(
            &mut streets,
            TripRequest {
                owner,
                origin,
                destination,
                mode,
            },
        )?;
    }
    for _ in 0..80 {
        assert!(!traffic
            .tick(&streets)?
            .iter()
            .any(|event| event.kind == TrafficEventKind::Arrived));
    }
    assert!(traffic.counters().conflicts > 0);
    let snapshot = traffic.checkpoint();
    let data = serde_json::to_vec(&snapshot)?;
    let restored: TrafficCheckpoint = serde_json::from_slice(&data)?;
    let mut resumed = Traffic::restore(&streets, restored)?;
    let mut arrivals = Vec::new();
    for _ in 0..800 {
        let events = traffic.tick(&streets)?;
        assert_eq!(events, resumed.tick(&streets)?);
        arrivals.extend(
            events
                .into_iter()
                .filter(|event| event.kind == TrafficEventKind::Arrived)
                .map(|event| event.trip.owner),
        );
    }
    assert_eq!(arrivals, [2, 1, 3]);
    assert_eq!(traffic.checkpoint(), resumed.checkpoint());
    Ok(())
}

#[test]
fn cancelled_boarding_and_incompatible_destinations_leave_no_vehicle_in_motion(
) -> anyhow::Result<()> {
    let mut streets = streets()?;
    let mut traffic = Traffic::default();
    let trip = TripRequest {
        owner: 9,
        origin: 1,
        destination: 2,
        mode: TravelMode::Vehicle,
    };
    traffic.start(&mut streets, trip)?;
    assert_eq!(traffic.cancel(9).unwrap().kind, TrafficEventKind::Cancelled);
    assert!(traffic.tick(&streets)?.is_empty());
    let inaccessible = TripRequest {
        destination: 4,
        ..trip
    };
    assert!(traffic.start(&mut streets, inaccessible).is_err());
    assert_eq!(traffic.counters().vehicles, 0);
    Ok(())
}
