//! Read the exact TONE resource selected by a script or SimBuilder.
use oh_formats::{
    character_materials::{parse_tone, Tone, ToneColor},
    types,
};

use super::{cas_catalog::species, managed_key, managed_key_bytes, with_cas_resource};
use crate::simulator_table::ObjectTable;

fn tone(bytes: [u8; 16]) -> Option<Tone> {
    let key = managed_key(bytes);
    if key.type_id != types::TONE {
        return None;
    }
    with_cas_resource(key, |data| Ok(parse_tone(data)?)).ok()
}

/// The first compatible group in hash-table order wins. The colors
/// within it stay in insertion order, including repeated shader values.
fn colors(rows: &[ToneColor], requested: u32) -> impl Iterator<Item = &ToneColor> {
    let mut order = ObjectTable::default();
    let group = rows
        .iter()
        .try_for_each(|row| order.insert(u64::from(row.applicability)).map(|_| ()))
        .and_then(|()| {
            order.iter().map(|key| key as u32).find(|&flags| {
                requested & 0x307f & !flags == 0 && species(flags) == species(requested)
            })
        });
    rows.iter()
        .filter(move |row| Some(row.applicability) == group)
}

pub(crate) fn count(key: [u8; 16], flags: u32) -> u32 {
    tone(key).map_or(0, |t| colors(&t.colors, flags).count() as u32)
}

pub(crate) fn genetic(key: [u8; 16], flags: u32, index: u32) -> bool {
    tone(key).is_some_and(|t| {
        colors(&t.colors, flags)
            .nth(index as usize)
            .is_some_and(|c| c.genetic)
    })
}

pub(crate) fn dominant(key: [u8; 16]) -> bool {
    tone(key).is_some_and(|t| t.dominant)
}

pub(crate) fn ramp(key: [u8; 16]) -> [u8; 16] {
    managed_key_bytes(tone(key).and_then(|t| t.ramp))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_obey_required_bits_species_and_group_order() {
        let row = |applicability, genetic| ToneColor {
            applicability,
            genetic,
            shader: [0; 3],
        };
        let rows = [row(0x1020, true), row(0x1420, false), row(0x1020, false)];
        assert_eq!(
            colors(&rows, 0x1120).map(|c| c.genetic).collect::<Vec<_>>(),
            [true, false]
        );
        assert_eq!(colors(&rows, 0x1420).count(), 1);
        assert_eq!(colors(&rows, 0x3020).count(), 0);
        assert!(colors(&rows, 0x1420).nth(1).is_none());
        // Both keys are even and share the same initial bucket.
        let overlapping = [row(0x1020, true), row(0x3030, false)];
        assert!(!colors(&overlapping, 0x1020).next().unwrap().genetic);
    }

    #[test]
    fn invalid_and_non_tone_keys_have_no_metadata() {
        assert_eq!(count([0; 16], 0), 0);
        assert!(!genetic([0; 16], 0, u32::MAX));
        assert!(!dominant([9; 16]));
        assert_eq!(ramp([9; 16]), [0; 16]);
        assert_eq!(crate::sim_builder::skin_ramp(0), [0; 16]);
    }
}
