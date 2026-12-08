use oh_world::neighborhood::{CellSpec, LotPlacement, Neighborhood, NeighborhoodSpec};

fn example() -> NeighborhoodSpec {
    NeighborhoodSpec {
        version: 1,
        name: "Test district".into(),
        cell_size: 48,
        cells: [-1, 0, 1]
            .into_iter()
            .zip(1..)
            .map(|(x, id)| CellSpec {
                coord: [x, 0],
                lots: vec![LotPlacement {
                    id,
                    offset: [4, 6],
                    source: format!("lot-{id}"),
                }],
            })
            .collect(),
    }
}

#[test]
fn resolves_half_open_cells_and_orders_nearby_requests() -> anyhow::Result<()> {
    let bytes = serde_json::to_vec(&example())?;
    let world = Neighborhood::parse(&bytes)?;
    assert_eq!(world.cell_at([-0.01, 9.]), Some([-1, 0]));
    assert_eq!(world.cell_at([0., 9.]), Some([0, 0]));
    assert_eq!(world.cell_at([48., 9.]), Some([1, 0]));
    assert_eq!(world.cell_at([f64::NAN, 0.]), None);
    assert_eq!(world.cell_at([f64::MAX, 0.]), None);
    let nearby = world.nearby([45., 24.], 1);
    assert_eq!(nearby, [[0, 0], [1, 0], [-1, 0]]);
    assert_eq!(
        world.lot(1).map(|(cell, lot)| (cell, lot.offset)),
        Some(([-1, 0], [4, 6]))
    );
    assert_eq!(world.cell_origin([-1, 0]), [-48., 0.]);
    assert_eq!(world.cell([3, 0]), None);
    Ok(())
}

#[test]
fn rejects_unknown_versions_ambiguous_ids_and_out_of_cell_lots() {
    let mut document = example();
    document.version = 2;
    assert!(Neighborhood::new(document).is_err());

    let mut document = example();
    document.cells[2].coord = document.cells[1].coord;
    assert!(Neighborhood::new(document).is_err());

    let mut document = example();
    document.cells[2].lots[0].id = document.cells[1].lots[0].id;
    assert!(Neighborhood::new(document).is_err());

    let mut document = example();
    document.cells[0].lots[0].offset = [1, document.cell_size];
    assert!(Neighborhood::new(document).is_err());
}
