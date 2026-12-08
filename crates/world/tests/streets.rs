use oh_world::{
    neighborhood::{CellSpec, LotPlacement, Neighborhood, NeighborhoodSpec},
    streets::{
        Entrance, StreetEdge, StreetKind, StreetNetwork, StreetNode, StreetRouteError, StreetSpec,
        TravelMode,
    },
};

fn world() -> anyhow::Result<(Neighborhood, StreetSpec)> {
    let neighborhood = Neighborhood::new(NeighborhoodSpec {
        version: 1,
        name: "Street test".into(),
        cell_size: 48,
        cells: (0..3)
            .map(|x| CellSpec {
                coord: [x, 0],
                lots: vec![LotPlacement {
                    id: x as u32 + 1,
                    offset: [4, 4],
                    source: "courtyard".into(),
                }],
            })
            .collect(),
    })?;
    let road = |id, from, to| StreetEdge {
        id,
        from,
        to,
        kind: StreetKind::Road,
    };
    let entrance = |lot, drive_node| Entrance {
        lot,
        walk_node: lot,
        drive_node,
        level: 1,
        local_xz_cm: [1200, 1800],
    };
    let spec = StreetSpec {
        version: 1,
        nodes: vec![
            StreetNode {
                id: 1,
                xz_cm: [1000, 3200],
            },
            StreetNode {
                id: 2,
                xz_cm: [5800, 3200],
            },
            StreetNode {
                id: 3,
                xz_cm: [10600, 3200],
            },
            StreetNode {
                id: 4,
                xz_cm: [5800, 4400],
            },
        ],
        edges: vec![
            road(1, 1, 2),
            road(2, 2, 3),
            road(3, 1, 4),
            road(4, 4, 3),
            road(5, 2, 1),
            StreetEdge {
                id: 6,
                from: 1,
                to: 2,
                kind: StreetKind::Sidewalk,
            },
            StreetEdge {
                id: 7,
                from: 2,
                to: 3,
                kind: StreetKind::Crossing,
            },
        ],
        entrances: vec![
            entrance(1, Some(1)),
            entrance(2, None),
            entrance(3, Some(3)),
        ],
    };
    Ok((neighborhood, spec))
}

#[test]
fn a_directed_route_spans_unloaded_cells_and_respects_modes() -> anyhow::Result<()> {
    let (city, spec) = world()?;
    let bytes = serde_json::to_vec(&spec)?;
    let mut network = StreetNetwork::new(&city, serde_json::from_slice(&bytes)?)?;
    let drive = network.route(1, 3, TravelMode::Vehicle)?;
    assert_eq!(drive.edges, [1, 2]);
    assert_eq!(drive.nodes, [1, 2, 3]);
    assert_eq!(drive.distance_cm, 9600);
    assert_eq!(network.route(1, 3, TravelMode::Foot)?.edges, [6, 7]);
    assert!(matches!(
        network.route(3, 1, TravelMode::Vehicle),
        Err(StreetRouteError::NoDirectedPath { .. })
    ));
    assert!(matches!(
        network.route(1, 2, TravelMode::Vehicle),
        Err(StreetRouteError::ModeUnavailable { lot: 2, .. })
    ));
    assert!(matches!(
        network.route(1, 99, TravelMode::Foot),
        Err(StreetRouteError::UnknownLot(99))
    ));
    Ok(())
}

#[test]
fn a_closure_and_reopening_invalidate_only_affected_routes() -> anyhow::Result<()> {
    let (city, mut spec) = world()?;
    spec.entrances[1].drive_node = Some(2);
    let mut network = StreetNetwork::new(&city, spec)?;
    let foot = network.route(1, 3, TravelMode::Foot)?;
    let westbound = network.route(2, 1, TravelMode::Vehicle)?;
    assert_eq!(westbound.edges, [5]);
    assert_eq!(network.route(1, 3, TravelMode::Vehicle)?.edges, [1, 2]);

    let affected = network.set_edge_open(2, false)?;
    assert_eq!(affected.len(), 1);
    assert_eq!(affected[0].mode, TravelMode::Vehicle);
    assert_eq!(network.route(1, 3, TravelMode::Vehicle)?.edges, [3, 4]);
    assert_eq!(network.route(1, 3, TravelMode::Foot)?, foot);

    assert_eq!(network.set_edge_open(4, false)?, affected);
    assert!(matches!(
        network.route(1, 3, TravelMode::Vehicle),
        Err(StreetRouteError::ClosedConnection { .. })
    ));
    network.set_edge_open(4, true)?;
    assert_eq!(network.route(1, 3, TravelMode::Vehicle)?.edges, [3, 4]);
    assert_eq!(network.set_edge_open(2, true)?, affected);
    assert_eq!(network.route(1, 3, TravelMode::Vehicle)?.edges, [1, 2]);
    assert_eq!(network.route(2, 1, TravelMode::Vehicle)?, westbound);
    Ok(())
}
