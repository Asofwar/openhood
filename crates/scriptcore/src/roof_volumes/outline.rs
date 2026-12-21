//! Horizontal coverage tests for the saved roof manager.

use crate::roof_surface::RoofShape;
pub(crate) use oh_world::lot_roof::contains;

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
            let shape = RoofShape {
                kind,
                start: piece.start,
                end: piece.end,
                square_ridge_x: roof.square_ridge_x,
                rise: piece.height,
            };
            if contains(shape, self.lot, point, eaves) {
                return Ok(true);
            }
        }
        Ok(false)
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
