use std::collections::BTreeSet;

use anyhow::{ensure, Context, Result};
use oh_formats::save_objects::{SavedClass, SavedObjects};

const GROUP_DATA_CLASS: &str = "ScriptCore.ScriptObjectGroupData";
const SAVED_LOT_CLASS: &str = "Sims3.Gameplay.Core.Lot+SavedData";
const OBJECT_LIST: &[u8] = b"\x20\x00\x21System.Collections.Generic.List`1\x00\x0dSystem.Object";

/// One saved lot and the World.OnLotAdded event flag supplied to the managed loader.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(C)]
pub(crate) struct SavedLotBinding {
    pub(crate) id: u64,
    pub(crate) editable: i32,
    pub(crate) reserved: i32,
}

/// Finds the global object group using the world lot attachment and the saved LDES index.
pub(super) fn global_group(
    graph: &SavedObjects<'_>,
    groups: impl IntoIterator<Item = (u64, usize)>,
    lot_ids: &BTreeSet<u64>,
) -> Result<u64> {
    let classes: Vec<_> = graph.classes().collect();
    let mut ordinary_lots = BTreeSet::new();
    let mut global = None;
    for (id, data_record) in groups {
        let has_lot = has_saved_lot(graph, &classes, data_record)?;
        if lot_ids.contains(&id) {
            ensure!(has_lot, "described save lot has no attached lot data");
            ensure!(
                ordinary_lots.insert(id),
                "duplicate described save lot group"
            );
        } else if has_lot {
            ensure!(
                id != 0 && global.replace(id).is_none(),
                "ambiguous global saved lot group"
            );
        }
    }
    ensure!(
        &ordinary_lots == lot_ids,
        "described saved lots are missing object groups"
    );
    global.context("missing global saved lot group")
}

fn has_saved_lot(
    graph: &SavedObjects<'_>,
    classes: &[SavedClass<'_>],
    data_record: usize,
) -> Result<bool> {
    let (class, data) = graph
        .typed_record(data_record)
        .context("saved lot group data record")?;
    let class = &classes[class];
    // A record without the two later lists comes from an older script assembly.
    let fields: Vec<_> = class
        .fields()
        .map(|field| (field.name, field.kind))
        .collect();
    let known = [("mObjects", 1), ("mObjectGuids", 1), ("mTaskIndices", 1)];
    ensure!(
        class.plain_name() == Some(GROUP_DATA_CLASS)
            && (fields == known || fields == known[..1])
            && data.len() == 4 * fields.len(),
        "unsupported saved object group data fields"
    );
    let list_ref = word(data, 0)?;
    let Some(list_index) = index(list_ref) else {
        return Ok(false);
    };
    let (list_class, list) = graph
        .typed_record(list_index)
        .context("saved attachment list")?;
    ensure!(
        classes[list_class].type_encoding() == OBJECT_LIST && list.len() == 4,
        "unsupported saved attachment list format"
    );
    let array_index = index(word(list, 0)?).context("missing saved attachment list array")?;
    let array = graph
        .record(array_index)
        .context("missing saved attachment record")?;
    ensure!(
        array.first() == Some(&0x11) && array.get(5) == Some(&0x10),
        "unsupported saved attachment array header"
    );
    let item_class = word(array, 6)? as usize;
    ensure!(
        classes.get(item_class).and_then(SavedClass::plain_name) == Some("System.Object"),
        "unsupported saved attachment array type"
    );
    let records = array
        .get(10..)
        .context("truncated saved attachment array")?;
    let count = word(array, 1)? as usize;
    ensure!(
        count.checked_mul(4) == Some(records.len()),
        "invalid saved attachment array length"
    );

    let mut saved_lot = false;
    for reference in records.chunks_exact(4) {
        let Some(record) = index(word(reference, 0)?) else {
            continue;
        };
        ensure!(
            record < graph.record_count(),
            "out-of-range saved attachment reference"
        );
        if let Some((class, _)) = graph.typed_record(record) {
            if classes[class].plain_name() == Some(SAVED_LOT_CLASS) {
                ensure!(!saved_lot, "duplicate saved lot attachment");
                saved_lot = true;
            }
        }
    }
    Ok(saved_lot)
}

fn index(reference: u32) -> Option<usize> {
    reference.checked_sub(1).map(|index| index as usize)
}

fn word(bytes: &[u8], offset: usize) -> Result<u32> {
    bytes
        .get(offset..)
        .and_then(|rest| rest.first_chunk())
        .copied()
        .map(u32::from_le_bytes)
        .context("truncated saved lot group field")
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_formats::save_objects;

    fn fixture() -> Vec<u8> {
        fixture_with(&["mObjects", "mObjectGuids", "mTaskIndices"])
    }

    fn fixture_with(fields: &[&str]) -> Vec<u8> {
        let mut bytes = vec![0; 28];
        bytes[0..4].copy_from_slice(&0x500u32.to_le_bytes());
        bytes[4..8].copy_from_slice(b"OBJS");
        let mut record_offsets = Vec::new();
        let mut record = |content: &[u8]| {
            record_offsets.push(bytes.len() as u32);
            bytes.extend_from_slice(content);
        };
        let end = 5 + 4 * fields.len();
        record(&[0x10, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0][..end]);
        record(&[0x10, 1, 0, 0, 0, 3, 0, 0, 0]);
        record(&[0x11, 1, 0, 0, 0, 0x10, 2, 0, 0, 0, 4, 0, 0, 0]);
        record(&[0x10, 3, 0, 0, 0]);
        record(&[0x10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0][..end]);
        let index_start = bytes.len() as u32;
        let record_count = record_offsets.len() as u32;
        for offset in record_offsets {
            bytes.extend_from_slice(&offset.to_le_bytes());
        }
        let class_start = bytes.len() as u32;
        bytes.extend([0, GROUP_DATA_CLASS.len() as u8]);
        bytes.extend_from_slice(GROUP_DATA_CLASS.as_bytes());
        bytes.push(fields.len() as u8);
        for name in fields {
            bytes.push(name.len() as u8);
            bytes.extend_from_slice(name.as_bytes());
            bytes.push(1);
        }
        bytes.extend_from_slice(OBJECT_LIST);
        bytes.push(0x7f);
        for name in ["System.Object", SAVED_LOT_CLASS] {
            bytes.extend([0, name.len() as u8]);
            bytes.extend_from_slice(name.as_bytes());
            bytes.push(0x7f);
        }
        let key_start = bytes.len() as u32;
        bytes.extend(0u32.to_le_bytes());
        for (index, field) in [4u32, record_count, class_start, index_start, key_start]
            .into_iter()
            .enumerate()
        {
            let start = 8 + index * 4;
            bytes[start..start + 4].copy_from_slice(&field.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn finds_only_the_non_described_lot_group_with_the_attachment() -> Result<()> {
        let bytes = fixture();
        let graph = save_objects::parse(&bytes)?;
        let lots = [100].into();
        assert_eq!(
            global_group(&graph, [(100, 0), (200, 0), (300, 4)], &lots)?,
            200
        );
        assert!(global_group(&graph, [(100, 0), (200, 0), (300, 0)], &lots).is_err());
        assert!(global_group(&graph, [(100, 4), (200, 0)], &lots).is_err());
        assert!(global_group(&graph, [(200, 0)], &lots).is_err());
        Ok(())
    }

    /// The world of the university test was written by an older assembly.
    #[test]
    fn reads_a_group_of_an_older_assembly() -> Result<()> {
        let bytes = fixture_with(&["mObjects"]);
        let graph = save_objects::parse(&bytes)?;
        assert_eq!(
            global_group(&graph, [(100, 0), (200, 0)], &[100].into())?,
            200
        );
        let bytes = fixture_with(&["mObjectGuids"]);
        let graph = save_objects::parse(&bytes)?;
        assert!(global_group(&graph, [(200, 0)], &Default::default()).is_err());
        Ok(())
    }
}
