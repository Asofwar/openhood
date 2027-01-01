//! Publish a roof edit and its companion records as one mounted snapshot.

use super::{display_levels, key, mounted, query, record_unimplemented, saved_resource, shapes};
use crate::{
    resources::{managed_key, managed_key_bytes},
    save_resource_scope,
    saved_native_reader::{rooms::exterior, scene_media, READERS},
};
use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{lot, types};

mod remove;

const RECORD: usize = 34;

fn rise(degrees: u32) -> f32 {
    let angle = (degrees as i32).clamp(15, 75);
    (f64::from(angle).to_radians().tan() * 0.5) as f32
}

fn degrees(rise: f32) -> u32 {
    let angle = (f64::from(rise) * 2.).atan().to_degrees() as f32;
    angle.clamp(15., 75.).round_ties_even() as u32
}

pub(crate) fn angle() -> u32 {
    display_levels::active()
        .and_then(|id| {
            query(id, "World_GetRoofSlopeAngleImpl", |_, roof| {
                Ok(degrees(roof.default_height))
            })
        })
        .unwrap_or(45)
}

pub(crate) fn curve() -> u32 {
    display_levels::active()
        .and_then(|id| {
            query(id, "World_GetPagodaRoofCurveChoiceImpl", |_, roof| {
                Ok(roof.pagoda_curve)
            })
        })
        .unwrap_or(2)
}

pub(crate) fn style(id: u64, default: bool) -> [u8; 16] {
    let entry = if default {
        "World_LotGetDefaultAutoRoofStyleImpl"
    } else {
        "World_LotGetAutoRoofStyleImpl"
    };
    let selected = query(id, entry, |package, roof| {
        if default {
            return Ok(oh_world::lot_roof::default_style_key());
        }
        let bytes =
            saved_resource(package, key(id, types::LOT_KEYS))?.context("missing roof keys")?;
        let keys = lot::parse_key_table(&bytes)?;
        let ordinal = roof.material_refs[1];
        if ordinal == 0 && !keys.keys.contains_key(&ordinal) {
            return Ok(key(0, 0));
        }
        keys.keys
            .get(&ordinal)
            .copied()
            .context("missing auto roof style")
    });
    managed_key_bytes(selected)
}

/// Reuse construction ordinals, including the all-zero key. Do not repurpose
/// the previous ordinal: the same table also supplies every existing piece.
fn select_style(bytes: &[u8], style: Tgi) -> Result<(u16, Option<Vec<u8>>)> {
    let table = lot::parse_editable_key_table(bytes)?;
    if let Some((&ordinal, _)) = table.keys.iter().find(|(_, value)| **value == style) {
        return Ok((ordinal, None));
    }
    let ordinal = (1..=u16::MAX)
        .find(|n| !table.keys.contains_key(n))
        .context("construction key table is full")?;
    let before_tail = bytes.len() - table.tail.len();
    let mut result = Vec::with_capacity(bytes.len() + 18);
    result.extend_from_slice(&bytes[..3]);
    result.extend_from_slice(&u32::try_from(table.keys.len() + 1)?.to_le_bytes());
    result.extend_from_slice(&bytes[7..before_tail]);
    result.extend_from_slice(&managed_key_bytes(Some(style)));
    result.extend_from_slice(&ordinal.to_le_bytes());
    result.extend_from_slice(table.tail);
    Ok((ordinal, Some(result)))
}

#[derive(Clone, Copy)]
enum Edit {
    Style(Tgi),
    Slope(u32),
    Curve(u32),
    Remove,
}

type Replacements = Vec<(Tgi, Vec<u8>)>;

fn prepare(package: &Package, id: u64, edit: Edit) -> Result<Replacements> {
    let mut changes = Vec::new();
    let roof_key = key(id, types::LOT_ROOF);
    let Some(source) = saved_resource(package, roof_key)? else {
        return Ok(changes);
    };
    let roof = lot::parse_roof(&source)?;
    let mut bytes = source.into_owned();
    // parse_roof validates both header variants of v6 and the exact record count.
    let first = bytes.len() - RECORD * roof.pieces.len();
    match edit {
        Edit::Style(style) => {
            let table_key = key(id, types::LOT_KEYS);
            let table =
                saved_resource(package, table_key)?.context("missing construction table")?;
            let (ordinal, expanded) = select_style(&table, style)?;
            if let Some(keys) = expanded {
                changes.push((table_key, keys));
            } else if ordinal == roof.material_refs[1] {
                return Ok(changes);
            }
            bytes[6..8].copy_from_slice(&ordinal.to_le_bytes());
        }
        Edit::Slope(angle) => {
            let new = rise(angle);
            let delta = new - roof.default_height;
            if delta == 0. {
                return Ok(changes);
            }
            bytes[8..12].copy_from_slice(&new.to_le_bytes());
            let (min, max) = (rise(15), rise(75));
            for (record, shape) in bytes[first..]
                .chunks_exact_mut(RECORD)
                .zip(shapes(package, id, &roof))
            {
                // Rectangular and diagonal mansards have a fixed rise.
                // Domes and octagonal mansards retain a stored rise even
                // though their physical height does not depend on it.
                if !matches!(shape.kind, 4 | 17 | 27 | 28) {
                    let value = (shape.rise + delta).clamp(min, max);
                    record[30..].copy_from_slice(&value.to_le_bytes());
                }
            }
        }
        Edit::Curve(ordinal) => {
            if ordinal == roof.pagoda_curve {
                return Ok(changes);
            }
            if bytes[..4] == 4_u32.to_le_bytes() {
                // Only the curve ordinal was added between v4 and v5.
                bytes[..4].copy_from_slice(&5_u32.to_le_bytes());
                bytes.splice(12..12, ordinal.to_le_bytes());
            } else {
                bytes[12..16].copy_from_slice(&ordinal.to_le_bytes());
            }
        }
        Edit::Remove => {
            remove::companions(package, id, &roof, &mut changes)?;
            if roof.pieces.is_empty() {
                return Ok(changes);
            }
            bytes.truncate(first);
            bytes[first - 4..].copy_from_slice(&0_u32.to_le_bytes());
        }
    }
    changes.push((roof_key, bytes));
    Ok(changes)
}

/// The list of outdoor rooms after the changes if they alter it: the roofs and
/// the style of the automatic one decide about it.
fn outdoors(package: &Package, id: u64, changes: &Replacements) -> Result<Option<(Tgi, Vec<u8>)>> {
    let edits = changes.iter().cloned();
    let edited = package.with_overlay(edits.map(|(key, bytes)| (key, Some(bytes))))?;
    // The edit itself stays possible on a lot that cannot be read in full.
    Ok(exterior::update(&edited, id).unwrap_or_else(|error| {
        eprintln!("Cannot list the outdoor rooms of a lot: {error:#}");
        None
    }))
}

fn apply(id: u64, edit: Edit, entry: &'static str) {
    let Some(previous) = mounted(id) else { return };
    let publish = || -> Result<()> {
        let mut changes = prepare(&previous, id, edit)?;
        if changes.is_empty() {
            return Ok(());
        }
        let relisted = outdoors(&previous, id, &changes)?;
        let redraw = relisted.is_some() || !matches!(edit, Edit::Style(_));
        changes.extend(relisted);
        // An active build tool owns publication and the matching undo
        // record. It can re-enter the native reader to apply that edit.
        if crate::user_tools::submit_roof(&previous, id, changes.clone()) {
            return Ok(());
        }
        // A style can grow the key table, a curve can upgrade the roof
        // header, and removal can shrink several streams in one edit.
        let changed = changes.iter().map(|(key, _)| *key).collect();
        let next =
            previous.with_overlay(changes.into_iter().map(|(key, bytes)| (key, Some(bytes))))?;
        let mut readers = READERS.lock().map_err(|_| anyhow::anyhow!("reader lock"))?;
        let Some(reader) = readers.active.as_mut() else {
            return Ok(());
        };
        ensure!(
            reader.lot_ids.contains(&id),
            "lot changed while editing roof"
        );
        save_resource_scope::install_lot(&previous, next, &changed, || Some(()))
            .context("lot changed while publishing roof")?;
        if !matches!(edit, Edit::Style(_)) {
            super::invalidate(reader, id, matches!(edit, Edit::Remove));
        }
        drop(readers);
        if redraw {
            scene_media::rebuild(id);
        }
        Ok(())
    };
    if publish().is_err() {
        record_unimplemented(entry);
    }
}

pub(crate) fn set_style(id: u64, bytes: [u8; 16]) {
    apply(
        id,
        Edit::Style(managed_key(bytes)),
        "World_LotSetAutoRoofStyleImpl",
    );
}

pub(crate) fn set_angle(degrees: u32) {
    if let Some(id) = display_levels::active() {
        apply(id, Edit::Slope(degrees), "World_SetRoofSlopeAngleImpl");
    }
}

pub(crate) fn set_curve(ordinal: u32) {
    if let Some(id) = display_levels::active() {
        apply(
            id,
            Edit::Curve(ordinal),
            "World_SetPagodaRoofCurveChoiceImpl",
        );
    }
}

pub(crate) fn remove_all(id: u64) {
    apply(id, Edit::Remove, "World_LotRemoveAllRoofsImpl");
}
