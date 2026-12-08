use std::collections::BTreeMap;

use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};

/// Signed cell coordinates on the world's horizontal X/Z plane.
pub type CellCoord = [i32; 2];

/// A lot's persistent identity, cell-local offset in meters, and authored source.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LotPlacement {
    pub id: u32,
    pub offset: [u32; 2],
    pub source: String,
}

/// One cell in the uniform grid with all lots whose bounds fit inside it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CellSpec {
    pub coord: CellCoord,
    pub lots: Vec<LotPlacement>,
}

/// The versioned authored neighborhood document, with its grid size in meters.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NeighborhoodSpec {
    pub version: u32,
    pub name: String,
    pub cell_size: u32,
    pub cells: Vec<CellSpec>,
}

/// Validated cells and lot IDs, available independently of streamed payloads.
pub struct Neighborhood {
    name: String,
    cell_size: u32,
    cells: BTreeMap<CellCoord, CellSpec>,
    lots: BTreeMap<u32, (CellCoord, usize)>,
}

impl Neighborhood {
    /// Parses a JSON neighborhood document and checks its stable identities.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        Self::new(serde_json::from_slice(bytes).context("invalid neighborhood document")?)
    }

    /// Indexes cells and lots while rejecting duplicate identifiers and invalid placements.
    pub fn new(spec: NeighborhoodSpec) -> Result<Self> {
        ensure!(spec.version == 1, "unsupported neighborhood version");
        ensure!(!spec.name.trim().is_empty(), "missing neighborhood name");
        ensure!(spec.cell_size != 0, "zero neighborhood cell size");
        ensure!(!spec.cells.is_empty(), "neighborhood has no cells");
        let mut cells = BTreeMap::new();
        let mut lots = BTreeMap::new();
        for cell in spec.cells {
            let coord = cell.coord;
            for (index, lot) in cell.lots.iter().enumerate() {
                ensure!(lot.id != 0, "zero lot ID in cell {coord:?}");
                ensure!(
                    !lot.source.trim().is_empty(),
                    "missing source for lot {}",
                    lot.id
                );
                ensure!(
                    lot.offset.iter().all(|&offset| offset < spec.cell_size),
                    "lot {} starts outside cell {coord:?}",
                    lot.id
                );
                ensure!(
                    lots.insert(lot.id, (coord, index)).is_none(),
                    "duplicate lot ID {}",
                    lot.id
                );
            }
            ensure!(
                cells.insert(coord, cell).is_none(),
                "duplicate cell {coord:?}"
            );
        }
        Ok(Self {
            name: spec.name,
            cell_size: spec.cell_size,
            cells,
            lots,
        })
    }

    /// The display name authored in the document.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The horizontal size of one cell in meters.
    pub fn cell_size(&self) -> u32 {
        self.cell_size
    }

    /// The authored cell metadata, if present in the neighborhood.
    pub fn cell(&self, coord: CellCoord) -> Option<&CellSpec> {
        self.cells.get(&coord)
    }

    /// All authored cells, ordered by coordinates.
    pub fn cells(&self) -> impl Iterator<Item = &CellSpec> + '_ {
        self.cells.values()
    }

    /// Resolves a stable lot ID without requesting its LotSpec.
    pub fn lot(&self, id: u32) -> Option<(CellCoord, &LotPlacement)> {
        let &(coord, index) = self.lots.get(&id)?;
        Some((coord, &self.cells[&coord].lots[index]))
    }

    /// Returns the world position of the cell's minimum X and Z boundaries.
    pub fn cell_origin(&self, coord: CellCoord) -> [f64; 2] {
        coord.map(|axis| f64::from(axis) * f64::from(self.cell_size))
    }

    /// Finds the half-open cell containing a finite world position.
    pub fn cell_at(&self, position: [f64; 2]) -> Option<CellCoord> {
        let coords = position.map(|axis| (axis / f64::from(self.cell_size)).floor());
        coords
            .iter()
            .all(|axis| (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(axis))
            .then(|| coords.map(|axis| axis as i32))
    }

    /// Returns authored cells within a grid radius, nearest cell center first.
    pub fn nearby(&self, position: [f64; 2], radius: u8) -> Vec<CellCoord> {
        let Some([x, z]) = self.cell_at(position) else {
            return Vec::new();
        };
        let radius = i32::from(radius);
        let x_range = [x.saturating_sub(radius), i32::MIN]..=[x.saturating_add(radius), i32::MAX];
        let z_range = z.saturating_sub(radius)..=z.saturating_add(radius);
        let half_cell = f64::from(self.cell_size) / 2.;
        let mut candidates: Vec<_> = self
            .cells
            .range(x_range)
            .filter_map(|(&coord, _)| {
                if !z_range.contains(&coord[1]) {
                    return None;
                }
                let [left, top] = self.cell_origin(coord);
                let distance = (left + half_cell - position[0]).powi(2)
                    + (top + half_cell - position[1]).powi(2);
                Some((distance, coord))
            })
            .collect();
        candidates.sort_unstable_by(|(distance_a, coord_a), (distance_b, coord_b)| {
            distance_a
                .total_cmp(distance_b)
                .then_with(|| coord_a.cmp(coord_b))
        });
        candidates.into_iter().map(|(_, coord)| coord).collect()
    }
}
