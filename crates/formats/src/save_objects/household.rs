use std::collections::HashSet;

use thiserror::Error;

use super::{take_number, take_type, SavedClass, SavedObjects};
use crate::save_metadata::ActiveHousehold;

const HOUSEHOLD: &str = "Sims3.Gameplay.CAS.Household";
const MEMBERS: &str = "Sims3.Gameplay.CAS.Household+Members";
const SIM_DESCRIPTION: &str = "Sims3.Gameplay.CAS.SimDescription";

const REFERENCE: u8 = 1;
const UNSIGNED_LONG: u8 = 15;
const STRUCT: u8 = 0x10;
const ARRAY: u8 = 0x11;
const ENUM: u8 = 0x17;
const MAX_FIELD_DEPTH: usize = 32;

/// Household membership verified in the persisted object graph.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SavedHousehold {
    /// Zero-based record index in the persisted object graph.
    pub record_index: usize,
    /// Stable IDs of the distinct linked member descriptions.
    pub member_ids: Vec<u64>,
}

/// The selected household could not be identified with verified member links.
#[derive(Debug, Error, Eq, PartialEq)]
pub enum HouseholdError {
    /// The selected household's ID and lot do not identify one object.
    #[error("no unique saved household matches the active household and lot")]
    Identity,
    /// A required record or field is malformed or unsupported.
    #[error("invalid saved household record or member reference")]
    InvalidRecord,
}

/// Matches the selected metadata to a saved household and verifies its members.
///
/// This reads persisted descriptions and reciprocal household references. It
/// does not instantiate managed objects or restore the running simulation. A
/// household can be played without a lot. Then only its ID is compared.
pub fn read_active_household(
    graph: &SavedObjects<'_>,
    active: ActiveHousehold,
) -> Result<SavedHousehold, HouseholdError> {
    if active.household_id == 0 {
        return Err(HouseholdError::Identity);
    }
    let classes: Vec<_> = graph.classes().collect();
    let mut active_record = None;
    for index in 0..graph.record_count() {
        let Some((class, body)) = graph.typed_record(index) else {
            continue;
        };
        if classes[class].plain_name() != Some(HOUSEHOLD) {
            continue;
        }
        let [id, lot, members] = select_fields(
            &classes,
            class,
            body,
            [
                ("mHouseholdId", UNSIGNED_LONG),
                ("mLotId", UNSIGNED_LONG),
                ("mMembers", REFERENCE),
            ],
        )
        .ok_or(HouseholdError::InvalidRecord)?;
        if id == active.household_id
            && (active.lot_id != 0 && lot != active.lot_id
                || active_record.replace((index, members)).is_some())
        {
            return Err(HouseholdError::Identity);
        }
    }
    let (index, members) = active_record.ok_or(HouseholdError::Identity)?;
    let member_ids =
        verify_members(graph, &classes, index, members).ok_or(HouseholdError::InvalidRecord)?;
    Ok(SavedHousehold {
        record_index: index,
        member_ids,
    })
}

fn verify_members(
    graph: &SavedObjects<'_>,
    classes: &[SavedClass<'_>],
    household_index: usize,
    members: u64,
) -> Option<Vec<u64>> {
    let (class, body) = graph.typed_record(reference_index(members)?)?;
    if classes[class].plain_name() != Some(MEMBERS) {
        return None;
    }
    let [list] = select_fields(classes, class, body, [("mAllSimDescriptions", REFERENCE)])?;
    let (class, body) = graph.typed_record(reference_index(list)?)?;
    if !is_description_list(&classes[class]) {
        return None;
    }
    let array_ref = u32::from_le_bytes(body.try_into().ok()?);
    let array = graph.record(reference_index(array_ref.into())?)?;
    let (&ARRAY, mut body) = array.split_first()? else {
        return None;
    };
    let count = usize::try_from(take_u32(&mut body)?).ok()?;
    let (&STRUCT, mut body) = body.split_first()? else {
        return None;
    };
    let element_class = usize::try_from(take_u32(&mut body)?).ok()?;
    if classes.get(element_class)?.plain_name() != Some(SIM_DESCRIPTION) {
        return None;
    }
    let references = body.chunks_exact(4);
    if count == 0 || !references.remainder().is_empty() || references.len() != count {
        return None;
    }

    let mut ids = HashSet::new();
    for reference in references {
        let index = reference_index(u32::from_le_bytes(reference.try_into().ok()?).into())?;
        let (class, body) = graph.typed_record(index)?;
        if class != element_class {
            return None;
        }
        let [id, owner] = select_fields(
            classes,
            class,
            body,
            [
                ("mSimDescriptionId", UNSIGNED_LONG),
                ("mHousehold", REFERENCE),
            ],
        )?;
        if id == 0 || reference_index(owner)? != household_index || !ids.insert(id) {
            return None;
        }
    }
    let mut ids: Vec<_> = ids.into_iter().collect();
    ids.sort_unstable();
    Some(ids)
}

fn is_description_list(class: &SavedClass<'_>) -> bool {
    let Some((&0x20, mut encoding)) = class.type_encoding().split_first() else {
        return false;
    };
    take_type(&mut encoding, 0) == Some(Some("System.Collections.Generic.List`1"))
        && take_type(&mut encoding, 0) == Some(Some(SIM_DESCRIPTION))
        && encoding.is_empty()
        && class.fields().next().is_none()
}

fn reference_index(reference: u64) -> Option<usize> {
    usize::try_from(reference.checked_sub(1)?).ok()
}

fn select_fields<const N: usize>(
    classes: &[SavedClass<'_>],
    class: usize,
    mut body: &[u8],
    wanted: [(&str, u8); N],
) -> Option<[u64; N]> {
    let mut values = [None; N];
    for field in classes.get(class)?.fields() {
        let value = read_field(classes, &mut body, field.kind, 0)?;
        if let Some(index) = wanted.iter().position(|(name, _)| *name == field.name) {
            if wanted[index].1 != field.kind || values[index].replace(value).is_some() {
                return None;
            }
        }
    }
    if !body.is_empty() {
        return None;
    }
    let mut selected = [0; N];
    for (result, value) in selected.iter_mut().zip(values) {
        *result = value?;
    }
    Some(selected)
}

fn read_field(classes: &[SavedClass<'_>], body: &mut &[u8], kind: u8, depth: usize) -> Option<u64> {
    if depth == MAX_FIELD_DEPTH {
        return None;
    }
    match kind {
        STRUCT => {
            let class = usize::try_from(take_u32(body)?).ok()?;
            for field in classes.get(class)?.fields() {
                read_field(classes, body, field.kind, depth + 1)?;
            }
            Some(0)
        }
        ENUM => {
            classes.get(take_number(body)?)?;
            let (&tag, rest) = body.split_first()?;
            *body = rest;
            match tag {
                3 | 9 | 10 | 14 | 15 => read_scalar(body, tag),
                _ => None,
            }
        }
        _ => read_scalar(body, kind),
    }
}

fn read_scalar(body: &mut &[u8], kind: u8) -> Option<u64> {
    match kind {
        2 | 3 => {
            let (&value, rest) = body.split_first()?;
            *body = rest;
            Some(value.into())
        }
        REFERENCE | 9 | 12 | 14 | 25 => Some(take_u32(body)?.into()),
        5 | 10 | UNSIGNED_LONG => {
            let (value, rest) = body.split_first_chunk()?;
            *body = rest;
            Some(u64::from_le_bytes(*value))
        }
        _ => None,
    }
}

fn take_u32(body: &mut &[u8]) -> Option<u32> {
    let (value, rest) = body.split_first_chunk()?;
    *body = rest;
    Some(u32::from_le_bytes(*value))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACTIVE: ActiveHousehold = ActiveHousehold {
        household_id: 31,
        lot_id: 44,
    };

    // All values in this graph are invented. References are one-based.
    fn fixture(reference_to_household: u32, members: &[u32]) -> Vec<u8> {
        fn word(bytes: &mut Vec<u8>, value: u32) {
            bytes.extend(value.to_le_bytes());
        }

        fn object(class: u32) -> Vec<u8> {
            let mut bytes = vec![0x10];
            word(&mut bytes, class);
            bytes
        }

        fn name(bytes: &mut Vec<u8>, value: &str) {
            bytes.push(u8::try_from(value.len()).unwrap());
            bytes.extend(value.as_bytes());
        }

        fn class(bytes: &mut Vec<u8>, plain_type: &str, fields: &[(&str, u8)]) {
            bytes.push(0);
            name(bytes, plain_type);
            bytes.push(u8::try_from(fields.len()).unwrap());
            for &(field, kind) in fields {
                name(bytes, field);
                bytes.push(kind);
            }
        }

        let mut household = object(0);
        household.extend(ACTIVE.household_id.to_le_bytes());
        household.extend(ACTIVE.lot_id.to_le_bytes());
        word(&mut household, 2);

        let mut holder = object(1);
        word(&mut holder, 3);

        let mut list = object(2);
        word(&mut list, 4);

        let mut array = vec![0x11];
        word(&mut array, u32::try_from(members.len()).unwrap());
        array.push(0x10);
        word(&mut array, 3);
        for &member in members {
            word(&mut array, member);
        }

        let mut sim = object(3);
        sim.extend(71_u64.to_le_bytes());
        word(&mut sim, reference_to_household);

        let mut bytes = vec![0; 28];
        let mut offsets = Vec::new();
        for record in [household, holder, list, array, sim] {
            word(&mut offsets, u32::try_from(bytes.len()).unwrap());
            bytes.extend(record);
        }
        let index_offset = u32::try_from(bytes.len()).unwrap();
        bytes.extend(offsets);

        let class_offset = u32::try_from(bytes.len()).unwrap();
        class(
            &mut bytes,
            HOUSEHOLD,
            &[("mHouseholdId", 15), ("mLotId", 15), ("mMembers", 1)],
        );
        class(&mut bytes, MEMBERS, &[("mAllSimDescriptions", 1)]);

        bytes.extend([0x20, 0]);
        name(&mut bytes, "System.Collections.Generic.List`1");
        bytes.push(0);
        name(&mut bytes, SIM_DESCRIPTION);
        bytes.push(0x7f);
        class(
            &mut bytes,
            SIM_DESCRIPTION,
            &[("mSimDescriptionId", 15), ("mHousehold", 1)],
        );

        let key_offset = u32::try_from(bytes.len()).unwrap();
        word(&mut bytes, 0);
        for (offset, value) in [
            (0, 1280_u32),
            (8, 4),
            (12, 5),
            (16, class_offset),
            (20, index_offset),
            (24, key_offset),
        ] {
            bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        bytes[4..8].copy_from_slice(b"OBJS");
        bytes
    }

    #[test]
    fn links_metadata_to_the_household_and_its_reciprocal_members() {
        let bytes = fixture(1, &[5]);
        let graph = super::super::parse(&bytes).unwrap();
        assert_eq!(
            read_active_household(&graph, ACTIVE).unwrap(),
            SavedHousehold {
                record_index: 0,
                member_ids: vec![71],
            }
        );
        assert!(read_active_household(
            &graph,
            ActiveHousehold {
                lot_id: 45,
                ..ACTIVE
            }
        )
        .is_err());
    }

    #[test]
    fn finds_a_household_that_is_played_without_a_lot() {
        let bytes = fixture(1, &[5]);
        let graph = super::super::parse(&bytes).unwrap();
        let homeless = ActiveHousehold {
            lot_id: 0,
            ..ACTIVE
        };
        let found = read_active_household(&graph, homeless).unwrap();
        assert_eq!((found.record_index, found.member_ids), (0, vec![71]));
        let nobody = ActiveHousehold {
            household_id: 0,
            lot_id: 0,
        };
        assert!(read_active_household(&graph, nobody).is_err());
    }

    #[test]
    fn rejects_duplicate_dangling_and_nonreciprocal_members() {
        for (household_ref, members) in [(1, &[5, 5][..]), (1, &[6][..]), (2, &[5][..])] {
            let bytes = fixture(household_ref, members);
            let graph = super::super::parse(&bytes).unwrap();
            assert!(read_active_household(&graph, ACTIVE).is_err());
        }
    }
}
