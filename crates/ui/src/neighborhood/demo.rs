use anyhow::{bail, ensure, Result};
use oh_world::{
    lot::{Axis, LotSpec, RoofShape},
    neighborhood::{CellCoord, CellSpec, LotPlacement, Neighborhood, NeighborhoodSpec},
    streets::{Entrance, StreetEdge, StreetKind, StreetNetwork, StreetNode, StreetSpec},
};

use crate::lot_data::demo::courtyard;

/// Lot occupied by the authored Courtyard household.
pub const HOME_LOT: u32 = 1;
/// Far eastern lot used to preview a trip across town.
pub const EAST_LOT: u32 = 15;
/// Camera jump targets on opposite sides of town.
pub const DISTRICTS: [(&str, CellCoord); 2] = [("West commons", [0, 1]), ("East terraces", [4, 2])];

/// Builds a reproducible neighborhood of twenty lots with stable placement IDs.
pub fn cedar_landing() -> Result<Neighborhood> {
    let sources = ["courtyard", "workshop", "terrace", "garden"];
    let mut cells = Vec::new();
    for z in 0..4 {
        for x in 0..5 {
            let number = (z * 5 + x) as usize;
            let source = if number == 0 {
                sources[0]
            } else {
                sources[(2 * x as usize + z as usize) % sources.len()]
            };
            cells.push(CellSpec {
                coord: [x, z],
                lots: vec![LotPlacement {
                    id: number as u32 + 1,
                    offset: [6 + (x as u32 % 2) * 4, 6 + (z as u32 % 2) * 4],
                    source: source.into(),
                }],
            });
        }
    }
    Neighborhood::new(NeighborhoodSpec {
        version: 1,
        name: "Cedar Landing".into(),
        cell_size: 38,
        cells,
    })
}

/// Builds Cedar Landing's directed roads, parallel walks, and marked crossings.
pub fn cedar_streets(city: &Neighborhood) -> Result<StreetNetwork> {
    ensure!(
        city.cell_size() == 38
            && city.cells().all(|cell| {
                let [x, z] = cell.coord;
                (0..5).contains(&x)
                    && (0..4).contains(&z)
                    && cell.lots.len() == 1
                    && cell.lots[0].id == (z * 5 + x + 1) as u32
            }),
        "invalid Cedar Landing street grid"
    );
    let mut spec = StreetSpec {
        version: 1,
        nodes: Vec::new(),
        edges: Vec::new(),
        entrances: Vec::new(),
    };
    let mut edge = |from, to, slot, kind| {
        spec.edges.push(StreetEdge {
            id: from * 8 + slot,
            from,
            to,
            kind,
        })
    };
    for cell in city.cells() {
        let lot = &cell.lots[0];
        let [left, top] = city
            .cell_origin(cell.coord)
            .map(|meters| (meters * 100.) as i32);
        let [drive, north, south] = street_nodes(lot.id);
        for (id, x, z) in [
            (drive, 1900, 3300),
            (north, 1580, 3000),
            (south, 1580, 3600),
        ] {
            spec.nodes.push(StreetNode {
                id,
                xz_cm: [left + x, top + z],
            });
        }
        spec.entrances.push(Entrance {
            lot: lot.id,
            walk_node: north,
            drive_node: Some(drive),
            level: 1,
            local_xz_cm: [1200, 1800],
        });
        edge(north, south, 5, StreetKind::Crossing);
        edge(south, north, 5, StreetKind::Crossing);
        let [x, z] = cell.coord;
        if let Some(next) = city.cell([x + 1, z]) {
            let [other_drive, other_north, other_south] = street_nodes(next.lots[0].id);
            edge(drive, other_drive, 1, StreetKind::Road);
            if cell.coord != [2, 1] {
                edge(other_drive, drive, 2, StreetKind::Road);
            }
            for (from, to) in [(north, other_north), (south, other_south)] {
                edge(from, to, 1, StreetKind::Sidewalk);
                edge(to, from, 2, StreetKind::Sidewalk);
            }
        }
        if let Some(next) = city.cell([x, z + 1]) {
            let [other_drive, other_north, _] = street_nodes(next.lots[0].id);
            edge(drive, other_drive, 3, StreetKind::Road);
            edge(other_drive, drive, 4, StreetKind::Road);
            edge(south, other_north, 3, StreetKind::Sidewalk);
            edge(other_north, south, 4, StreetKind::Sidewalk);
        }
    }
    StreetNetwork::new(city, spec)
}

fn street_nodes(lot: u32) -> [u32; 3] {
    [3 * lot, 3 * lot + 1, 3 * lot + 2]
}

/// Produces a fresh authored lot for the source named by a Cedar Landing placement.
pub fn load_lot(placement: &LotPlacement) -> Result<LotSpec> {
    let mut lot = courtyard();
    let (wall, roof, shape) = match placement.source.as_str() {
        "courtyard" => return Ok(lot),
        "workshop" => (
            [195, 143, 105, 255],
            [114, 65, 51, 255],
            RoofShape::Gable {
                axis: Axis::X,
                rise: 2.3,
            },
        ),
        "terrace" => ([166, 181, 179, 255], [48, 81, 82, 255], RoofShape::Flat),
        "garden" => (
            [202, 197, 161, 255],
            [92, 112, 77, 255],
            RoofShape::Gable {
                axis: Axis::Z,
                rise: 1.2,
            },
        ),
        source => bail!("unknown Cedar Landing lot source {source}"),
    };
    for face in &mut lot.walls {
        if face.level == 2 {
            face.height = 2.7;
        }
    }
    for material in &mut lot.materials {
        if lot.walls.iter().any(|face| face.material == material.id) {
            material.color = wall;
        }
        if lot.roofs.iter().any(|face| face.material == material.id) {
            material.color = roof;
        }
    }
    for surface in &mut lot.roofs {
        surface.shape = shape;
    }
    lot.validate()?;
    Ok(lot)
}
