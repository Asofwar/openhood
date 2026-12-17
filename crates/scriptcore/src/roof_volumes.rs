//! Exact floor and footprint checks for supported saved roof constructions.

use anyhow::Result;
use oh_formats::lot::RoofPiece;

pub(crate) mod outline;

#[cfg(native_stubs)]
use {
    anyhow::ensure,
    oh_dbpf::{Package, Tgi},
    oh_formats::{lot, objd, types},
    std::{borrow::Cow, collections::HashMap},
};

#[cfg(native_stubs)]
const CONSTRUCTION_KEYS: u32 = 0x05ed_1226;
#[cfg(native_stubs)]
const ROOF_STYLE: u32 = 0x91ed_bd3e;

/// Tests the saved roof volumes at exactly the requested lot-local floor.
///
/// Returns None when the selected floor has unresolved roof coverage.
#[cfg(native_stubs)]
pub(super) fn covers(
    package: &Package,
    lot_id: u64,
    dimensions: [u32; 2],
    position: [f32; 2],
    level: i32,
) -> Result<Option<bool>> {
    if !position.iter().all(|axis| axis.is_finite()) {
        return Ok(None);
    }
    let key = Tgi {
        type_id: types::LOT_ROOF,
        group: 0,
        instance: lot_id,
    };
    let Some(resource) = saved_resource(package, key)? else {
        return Ok(None);
    };
    let roof = lot::parse_roof(&resource)?;
    if !roof.pieces.iter().any(|piece| piece.floors[0] == level) {
        return Ok(Some(false));
    }
    let Some(key_bytes) = saved_resource(
        package,
        Tgi {
            type_id: CONSTRUCTION_KEYS,
            ..key
        },
    )?
    else {
        return Ok(None);
    };
    let keys = lot::parse_key_table(&key_bytes)?;
    let mut styles = HashMap::new();
    covers_pieces(&roof.pieces, dimensions, position, level, |ordinal| {
        let Some(&key) = keys
            .keys
            .get(&ordinal)
            .filter(|key| key.type_id == ROOF_STYLE)
        else {
            return Ok(None);
        };
        if let Some(style) = styles.get(&key) {
            return Ok(*style);
        }
        let style = read_style(package, key)?;
        styles.insert(key, style);
        Ok(style)
    })
}

#[cfg(native_stubs)]
pub(crate) fn saved_resource(package: &Package, key: Tgi) -> Result<Option<Cow<'_, [u8]>>> {
    let mut entries = package.entries().iter().filter(|entry| entry.tgi == key);
    let Some(entry) = entries.next() else {
        return Ok(None);
    };
    ensure!(
        entries.next().is_none(),
        "duplicate saved roof resource {key}"
    );
    Ok(Some(package.read(entry)?))
}

#[cfg(native_stubs)]
pub(super) fn read_style(package: &Package, key: Tgi) -> Result<Option<(u32, u32)>> {
    let resource = match saved_resource(package, key)? {
        Some(resource) => resource,
        None => {
            let vfs = crate::resources::player_vfs()?;
            let Some(entry) = vfs.get(&key) else {
                return Ok(None);
            };
            vfs.read(&entry)?
        }
    };
    let style = objd::parse_roof_style(&resource)?;
    Ok(Some((style.kind, style.flags)))
}

fn covers_pieces(
    pieces: &[RoofPiece],
    dimensions: [u32; 2],
    position: [f32; 2],
    level: i32,
    mut style: impl FnMut(u16) -> Result<Option<(u32, u32)>>,
) -> Result<Option<bool>> {
    let mut known = true;
    let dimensions = dimensions.map(|axis| axis as f32);
    for piece in pieces.iter().filter(|piece| piece.floors[0] == level) {
        let min: [f32; 2] = std::array::from_fn(|axis| piece.start[axis].min(piece.end[axis]));
        let max: [f32; 2] = std::array::from_fn(|axis| piece.start[axis].max(piece.end[axis]));
        if piece.floors[1] != level
            || (0..2).any(|axis| {
                min[axis] < 0.0
                    || max[axis] > dimensions[axis]
                    || min[axis] >= max[axis]
                    || min[axis].fract() != 0.0
                    || max[axis].fract() != 0.0
            })
            || !matches!(style(piece.shape_ref)?, Some((1 | 3 | 5 | 6, 0)))
        {
            known = false;
            continue;
        }
        // These kinds share the coverage predicates (vtable `+0x48`, `+0x50`)
        // and differ only in which ends get the 0.5 overhang,
        // which the second predicate removes again.
        if (0..2).all(|axis| (min[axis]..=max[axis]).contains(&position[axis])) {
            return Ok(Some(true));
        }
    }
    Ok(known.then_some(false))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece(start: [f32; 2], end: [f32; 2], level: i32, shape_ref: u16) -> RoofPiece {
        RoofPiece {
            id: 1,
            start,
            end,
            floors: [level, level],
            shape_ref,
            height: 0.0,
        }
    }

    #[test]
    fn roof_coverage_uses_the_inclusive_authored_rectangle_for_each_floor() -> Result<()> {
        let roofs = [
            piece([7.0, 8.0], [2.0, 3.0], 2, 5),
            piece([6.0, 6.0], [9.0, 9.0], 1, 6),
        ];
        let check = |point, floor| {
            covers_pieces(&roofs, [10, 10], point, floor, |shape| {
                Ok(Some((u32::from(shape), 0)))
            })
        };
        assert_eq!(check([2.0, 3.0], 2)?, Some(true));
        assert_eq!(check([7.0, 8.0], 2)?, Some(true));
        assert_eq!(check([1.75, 3.0], 2)?, Some(false));
        assert_eq!(check([7.25, 8.0], 2)?, Some(false));
        assert_eq!(check([4.0, 4.0], 1)?, Some(false));
        assert_eq!(check([8.0, 8.0], 1)?, Some(true));
        assert_eq!(check([8.0, 8.0], 2)?, Some(false));
        assert_eq!(check([4.0, 4.0], -1)?, Some(false));
        // Kind 3 covers the same rectangle; kind 2 is not verified.
        let kinds = [piece([2.0, 34.0], [7.0, 38.0], 1, 3)];
        let kind = |point| {
            covers_pieces(&kinds, [40, 40], point, 1, |shape| {
                Ok(Some((u32::from(shape), 0)))
            })
        };
        assert_eq!(kind([7.0, 34.0])?, Some(true));
        assert_eq!(kind([32.8, 18.4])?, Some(false));
        let unverified = [piece([2.0, 34.0], [7.0, 38.0], 1, 2)];
        assert_eq!(
            covers_pieces(&unverified, [40, 40], [32.8, 18.4], 1, |shape| Ok(Some((
                u32::from(shape),
                0
            ))))?,
            None
        );
        Ok(())
    }

    #[test]
    fn unverified_shapes_do_not_prove_clear_or_override_known_coverage() -> Result<()> {
        let roofs = [
            piece([2.0, 3.0], [7.0, 8.0], 2, 9),
            piece([2.0, 3.0], [7.0, 8.0], 2, 1),
        ];
        let check = |point| {
            covers_pieces(&roofs, [10, 10], point, 2, |shape| {
                Ok(Some((u32::from(shape), 0)))
            })
        };
        assert_eq!(check([4.0, 4.0])?, Some(true));
        assert_eq!(check([1.0, 1.0])?, None);
        Ok(())
    }

    #[cfg(native_stubs)]
    #[test]
    #[ignore = "requires the installed game, P01 save, and boot scratch"]
    fn p01_aurora_roof_coverage_resolves_saved_edges_and_floor_gaps() -> Result<()> {
        use crate::save_slot::IndexedSaveSlot;
        use anyhow::Context;

        let save = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing P01 save slot")?;
        let slot = IndexedSaveSlot::open(std::path::Path::new(&save))?;
        let package = slot.active_world();
        let lot_id = 0xae66_0050_4969_0af0;
        let lot_key = slot.active_lot_key(lot_id).context("missing P01 lot key")?;
        let bytes = saved_resource(package, lot_key)?.context("missing P01 lot description")?;
        let lot = lot::parse_description(&bytes)?;
        let roof = saved_resource(
            package,
            Tgi {
                type_id: types::LOT_ROOF,
                group: 0,
                instance: lot_id,
            },
        )?
        .context("missing P01 lot roof")?;
        assert_eq!(roof.len(), 604);
        assert_eq!(lot::parse_roof(&roof)?.pieces.len(), 17);
        let check = |point, level| covers(package, lot_id, lot.dimensions, point, level);
        assert_eq!(check([14.0, 33.0], 1)?, Some(true));
        assert_eq!(check([29.5, 33.0], 1)?, Some(false));
        assert_eq!(check([14.0, 11.0], 2)?, Some(true));
        assert_eq!(check([13.75, 11.0], 2)?, Some(false));
        assert_eq!(check([18.0, 32.0], 2)?, Some(true));
        assert_eq!(check([18.0, 32.0], 3)?, Some(false));
        assert_eq!(check([29.0, 33.0], 3)?, Some(true));
        assert_eq!(check([29.5, 33.0], 3)?, Some(false));
        assert_eq!(check([40.0, 33.0], 3)?, Some(true));
        assert_eq!(check([40.0, 33.0], 4)?, Some(false));
        Ok(())
    }
}
