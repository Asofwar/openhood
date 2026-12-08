use anyhow::{bail, Result};
use oh_world::{
    lot::{Axis, LotSpec, RoofShape},
    neighborhood::{CellCoord, CellSpec, LotPlacement, Neighborhood, NeighborhoodSpec},
};

use crate::lot_data::demo::courtyard;

/// Lot occupied by the authored Courtyard household.
pub const HOME_LOT: u32 = 1;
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
