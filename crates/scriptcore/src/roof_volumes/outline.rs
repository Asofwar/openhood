//! Horizontal coverage tests for the saved roof manager.

use crate::roof_surface::RoofShape;
pub(crate) use oh_world::lot_roof::contains;
#[cfg(native_stubs)]
use oh_world::lot_roof::{constructed_kind, shelters};

#[cfg(native_stubs)]
use {
    super::{read_style, saved_resource},
    anyhow::{Context, Result},
    oh_dbpf::{Package, Tgi},
    oh_formats::{lot, types},
    std::collections::{BTreeMap, HashMap},
};

#[cfg(test)]
mod tests;

/// One lot's roof manager for vertical queries. A product is resolved
/// only when a scan reaches a piece that needs it.
#[cfg(native_stubs)]
pub(crate) struct Roofs {
    id: u64,
    lot: Point,
    roof: Option<lot::Roof>,
    keys: Option<BTreeMap<u16, Tgi>>,
    styles: HashMap<u16, u32>,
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
            id,
            lot: size.map(|n| n as f32),
            roof,
            keys: None,
            styles: HashMap::new(),
        })
    }

    /// The pieces whose products resolve, and why the first other did not.
    pub(crate) fn plan(mut self, package: &Package) -> (RoofPlan, Option<anyhow::Error>) {
        let mut pieces = Vec::new();
        let mut failure = None;
        if let Some(roof) = &self.roof {
            for piece in &roof.pieces {
                let kind = match self.styles.get(&piece.shape_ref) {
                    Some(kind) => *kind,
                    None => match style_kind(package, self.id, &mut self.keys, piece.shape_ref) {
                        Ok(kind) => {
                            self.styles.insert(piece.shape_ref, kind);
                            kind
                        }
                        Err(error) => {
                            failure.get_or_insert(error);
                            continue;
                        }
                    },
                };
                pieces.push((piece.floors[0], shape(roof, piece, kind)));
            }
        }
        let plan = RoofPlan {
            lot: self.lot,
            pieces,
        };
        (plan, failure)
    }

    /// `package` is the one these roofs were read from.
    pub(crate) fn covers(
        &mut self,
        package: &Package,
        point: Point,
        level: i32,
        eaves: bool,
    ) -> Result<bool> {
        let Some(roof) = self.roof.as_ref().filter(|_| level >= 0) else {
            return Ok(false);
        };
        for piece in roof.pieces.iter().filter(|p| p.floors[0] == level) {
            let kind = match self.styles.entry(piece.shape_ref) {
                std::collections::hash_map::Entry::Occupied(value) => *value.get(),
                std::collections::hash_map::Entry::Vacant(slot) => {
                    let kind = style_kind(package, self.id, &mut self.keys, piece.shape_ref)?;
                    *slot.insert(kind)
                }
            };
            if contains(shape(roof, piece, kind), self.lot, point, eaves) {
                return Ok(true);
            }
        }
        Ok(false)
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
fn style_kind(
    package: &Package,
    id: u64,
    keys: &mut Option<BTreeMap<u16, Tgi>>,
    ordinal: u16,
) -> Result<u32> {
    let keys = match keys {
        Some(table) => table,
        None => {
            let key = Tgi {
                type_id: types::LOT_KEYS,
                group: 0,
                instance: id,
            };
            let bytes = saved_resource(package, key)?.context("missing roof keys")?;
            keys.insert(lot::parse_key_table(&bytes)?.keys)
        }
    };
    let key = keys
        .get(&ordinal)
        .filter(|key| key.type_id == types::ROOF_STYLE)
        .context("missing roof style key")?;
    let (kind, _) = read_style(package, *key)?.context("missing roof style")?;
    Ok(kind)
}

#[cfg(native_stubs)]
type Point = [f32; 2];
