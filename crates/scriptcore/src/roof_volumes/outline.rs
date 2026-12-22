//! Horizontal coverage tests for the saved roof manager.

use crate::roof_surface::RoofShape;
pub(crate) use oh_world::lot_roof::contains;
#[cfg(native_stubs)]
use oh_world::lot_roof::{constructed_kind, shelters};

#[cfg(native_stubs)]
use {
    super::{saved_resource, Kinds},
    anyhow::Result,
    oh_dbpf::{Package, Tgi},
    oh_formats::{lot, types},
};

#[cfg(test)]
mod tests;

/// One lot's roof manager for vertical queries. A product is resolved
/// only when a scan reaches a piece that needs it.
#[cfg(native_stubs)]
pub(crate) struct Roofs {
    lot: Point,
    roof: Option<lot::Roof>,
    kinds: Kinds,
}

#[cfg(native_stubs)]
impl Roofs {
    pub(crate) fn read(package: &Package, id: u64, size: [u32; 2]) -> Result<Self> {
        let key = Tgi {
            type_id: types::LOT_ROOF,
            group: 0,
            instance: id,
        };
        let roof = saved_resource(package, key)?
            .map(|bytes| lot::parse_roof(&bytes))
            .transpose()?;
        Ok(Self {
            lot: size.map(|n| n as f32),
            roof,
            kinds: Kinds::new(id),
        })
    }

    /// All pieces with their kinds.
    pub(crate) fn plan(mut self, package: &Package) -> RoofPlan {
        let mut pieces = Vec::new();
        if let Some(roof) = &self.roof {
            for piece in &roof.pieces {
                let kind = self.kinds.kind(package, piece.shape_ref);
                pieces.push((piece.floors[0], shape(roof, piece, kind)));
            }
        }
        RoofPlan {
            lot: self.lot,
            pieces,
        }
    }

    /// `package` is the one these roofs were read from.
    pub(crate) fn covers(
        &mut self,
        package: &Package,
        point: Point,
        level: i32,
        eaves: bool,
    ) -> bool {
        let Some(roof) = self.roof.as_ref().filter(|_| level >= 0) else {
            return false;
        };
        roof.pieces
            .iter()
            .filter(|piece| piece.floors[0] == level)
            .any(|piece| {
                let kind = self.kinds.kind(package, piece.shape_ref);
                contains(shape(roof, piece, kind), self.lot, point, eaves)
            })
    }
}

/// The roofs of one lot as the weather meets them.
#[cfg(native_stubs)]
#[derive(Default)]
pub(crate) struct RoofPlan {
    lot: Point,
    /// Level and shape.
    pieces: Vec<(i32, RoofShape)>,
}

#[cfg(native_stubs)]
impl RoofPlan {
    /// Whether a roof keeps snow and puddles off a floor of `level`. Half
    /// gables, half hips and mansards shelter their own level and those
    /// below. All other kinds shelter their whole column, floors above the
    /// roof included.
    pub(crate) fn keeps_dry(&self, point: Point, level: i32) -> bool {
        self.pieces.iter().any(|&(own, shape)| {
            let partial = matches!(constructed_kind(shape), 3 | 4 | 6 | 12 | 14 | 17 | 27..=30);
            own >= if partial { level } else { 0 } && shelters(shape, self.lot, point)
        })
    }

    /// Whether a roof stops leaves that fall to `level`. Eaves count on the
    /// levels above it only.
    pub(crate) fn stops_leaves(&self, point: Point, level: i32) -> bool {
        self.pieces.iter().any(|&(own, shape)| {
            own >= level.max(0) && contains(shape, self.lot, point, own > level)
        })
    }
}

#[cfg(native_stubs)]
fn shape(roof: &lot::Roof, piece: &lot::RoofPiece, kind: u32) -> RoofShape {
    RoofShape {
        kind,
        start: piece.start,
        end: piece.end,
        square_ridge_x: roof.square_ridge_x,
        rise: piece.height,
    }
}

#[cfg(native_stubs)]
type Point = [f32; 2];
